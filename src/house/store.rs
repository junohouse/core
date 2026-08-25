//! Persistence — three SQLite files, deliberately.
//!
//! | File | Contents | Shape |
//! | --- | --- | --- |
//! | `config.db` | Rooms, devices, wiring, automations, installed drivers | Small, rarely written, **the backup artifact** |
//! | `state.db` | Last-known value per binding, and each driver's per-device memory | Small, hot, disposable |
//! | `history.db` | The event stream | Large, append-only, WAL, pruned |
//!
//! Separated so that "export this project" is one file with no event noise in it, a corrupt
//! history cannot take the project with it, and the history writer's churn never blocks a
//! config read. Restoring a house to a new controller is `config.db` and nothing else.
//!
//! History is a product feature, not telemetry: "I noticed you turn off the lamp when you
//! watch TV at night — want me to do that for you?" is a query over that table. It exists
//! from day one or that feature never ships.

use crate::driver::{Args, DeviceId};
use crate::house::automation::{Automation, AutomationId};
use crate::house::project::{BindingId, Project};
use crate::runtime::{Journalled, Runtime};
use anyhow::{Context, Result};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::Path;

/// Bumped when a schema change needs a migration. Refusing to open a newer file is safer than
/// reading it wrong.
///
/// 2 — history events carry `cause`/`actor`, and `config.db` holds mined suggestions.
/// 3 — a mined suggestion carries the reviewer's verdict, so nothing is offered unreviewed.
/// 4 — history records what was *asked*, not only what changed. See [`Store::record_intent`].
/// 5 — the house can be told things about itself, review-gated. See [`Store::record_note`].
/// 6 — automation proposals, verification, review, activation and execution have an append-only
///      audit trail in `history.db`.
///
/// Deliberately **not** bumped for the `underlay` table. Every statement in [`Store::migrate`] is
/// `IF NOT EXISTS` and runs on every open, so an older `config.db` comes forward with no migration
/// step — while a bump is a one-way door, because the check below refuses a file written by a
/// newer build by design. Bump this when a change would make an older controller *misread* what is
/// already there; a table it has never heard of is not that.
pub const SCHEMA: i64 = 6;

/// Every `cause` value that means a person did it.
///
/// A set rather than an equality because the person surfaces are stored separately — `voice`,
/// `ui`, `panel`, and bare `person` for a caller that did not say. Written as SQL here so every
/// query that means "a person did this" says the same thing; getting it wrong in one query would
/// silently drop a whole surface's worth of evidence.
pub const PERSON_CAUSES: &str = "('person', 'voice', 'ui', 'panel')";

pub struct Store {
    config: Connection,
    state: Connection,
    history: Connection,
}

/// One row of the house's durable history, whatever it was about.
///
/// `binding` and `room` are each null on the rows that are not about one — a state change names a
/// binding, a room resolving its source names a room, and a rule firing names neither.
#[derive(Debug, Clone, serde::Serialize)]
pub struct HistoryRow {
    pub at: i64,
    pub binding: Option<BindingId>,
    pub room: Option<crate::house::project::RoomId>,
    /// `state` | `event` | `fired` | `room`.
    pub kind: String,
    pub key: Option<String>,
    pub value: Option<Value>,
    /// `person` | `automation` | `device`, when it was recorded. See `runtime::Cause`.
    pub cause: Option<String>,
    /// Which rule, when one is responsible.
    pub actor: Option<i64>,
    /// Which resident, when one said. `None` is unattributed — a keypad, a rule, or somebody who
    /// deliberately chose not to be named. Never inferred: see `crate::runtime::By`.
    pub person: Option<String>,
    /// What they were holding: `ios`, `webui`, `osd:Kitchen`, `respeaker:Kitchen`.
    pub origin: Option<String>,
}

/// Something somebody asked the house for, and how it went.
#[derive(Debug, Clone, Default)]
pub struct Intent {
    /// `voice`, `ui`, or `panel`.
    pub surface: String,
    pub room: Option<u32>,
    /// What was said, when it was spoken. Empty for a button press.
    pub said: String,
    /// The tool that ran.
    pub tool: String,
    /// What it was aimed at — a device name, a room, a scene. As the person named it, not as core
    /// resolved it, because when the resolution *failed* their words are the only thing there is.
    pub target: String,
    /// `ok`, or a short refusal.
    pub outcome: String,
    pub detail: String,
    /// Who asked and from what, on the same terms as `HistoryRow`. Empty for unattributed.
    pub person: String,
    pub origin: String,
}

/// Something the house has been told, or would like to be told, about one context-graph object.
///
/// Note what is *not* here: any field a rule could be built from. A note is prose such as "this
/// room is a through-route" or "this shade catches on the left". It earns its keep by making
/// downstream reasoning better, but cannot switch anything on.
#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct Note {
    pub id: i64,
    pub at: i64,
    /// Historic column name: a legacy room's stable key, or a context-graph subject id.
    pub room: String,
    pub note: String,
    /// Why the assistant believes it. Weighed by a reviewer; never presented as fact.
    pub because: String,
    pub source: String,
    /// `pending`, `approved`, or `rejected`. Nothing is believed while it is pending.
    pub review: String,
    pub review_notes: String,
    pub reviewed_at: i64,
    pub fingerprint: String,
}

/// A request the house keeps refusing.
#[derive(Debug, Clone, serde::Serialize)]
pub struct UnmetRequest {
    pub target: String,
    pub outcome: String,
    pub times: i64,
    pub last_at: i64,
    /// How many different ways it was phrased. Several phrasings for one target is somebody
    /// trying to find the words for something they expect to exist.
    pub phrasings: i64,
    pub example: String,
}

/// One row of the suggestions table.
///
/// A struct rather than a tuple because it grew from five columns to eight and a caller reading
/// `row.4` was already hard to check; `row.review` is not.
#[derive(Debug, Clone)]
pub struct StoredSuggestion {
    pub id: i64,
    pub fingerprint: String,
    pub doc: String,
    pub status: String,
    /// Unix seconds a snooze expires at; 0 otherwise.
    pub until: i64,
    pub review: String,
    pub review_notes: String,
    pub reviewed_at: i64,
}

/// Somebody who lives here.
#[derive(Debug, Clone, serde::Serialize)]
pub struct Person {
    pub id: i64,
    pub name: String,
    /// Blank for somebody who never leaves the LAN. Only remote access needs an address.
    pub email: String,
    /// `owner`, `resident`, or `guest`.
    pub role: String,
    pub created: i64,
    /// `''`, `active`, or `revoked`.
    pub remote: String,
    pub remote_at: i64,
}

/// One access credential owned by a household identity.
///
/// The numeric value is deliberately absent. This is the shape served to browsers and remote
/// clients; the write-only value lives in [`AccessCodeMaterial`] and only crosses the driver
/// boundary while Core is reconciling a panel assignment.
#[derive(Debug, Clone, serde::Serialize)]
pub struct AccessCode {
    pub id: i64,
    pub person: i64,
    pub label: String,
    /// `permanent`, `temporary`, or `rotating`.
    pub kind: String,
    /// Four or six today. Kept with the record so a generated rotation preserves the panel's
    /// configured code width without ever reading the old value back to a client.
    pub digits: i64,
    pub valid_from: i64,
    /// Unix seconds; 0 means no expiry.
    pub valid_until: i64,
    /// Days between rotations; 0 for a code that does not rotate.
    pub rotation_days: i64,
    /// Unix seconds when the next rotation is due; 0 otherwise.
    pub rotate_at: i64,
    pub created: i64,
    pub updated: i64,
}

/// The write-only half of an access credential.
///
/// Never serializable: a new UI process, a paired phone, and an export may carry this through
/// their purpose-built paths, but an ordinary `GET /access-codes` cannot reveal it by accident.
#[derive(Debug, Clone)]
pub struct AccessCodeMaterial {
    pub access: AccessCode,
    pub code: String,
}

/// Desired placement of one Core-owned credential on one security panel.
#[derive(Debug, Clone, serde::Serialize)]
pub struct AccessCodeAssignment {
    pub code: i64,
    pub panel: u32,
    /// False is a removal that a temporarily unreachable panel has not acknowledged yet.
    pub desired: bool,
    /// `pending`, `sent`, `unsupported`, or `failed`.
    pub status: String,
    pub detail: String,
    pub applied_at: i64,
    pub updated: i64,
}

/// A device that has been paired, and its pinned key.
#[derive(Debug, Clone, serde::Serialize)]
pub struct Peer {
    /// SHA-256 of the public key, hex. What a request identifies itself as.
    pub fingerprint: String,
    pub pubkey: String,
    /// What to call it on screen — "Sam's iPhone", "Kitchen panel".
    pub label: String,
    /// Who is holding it. `None` for a shared panel, which belongs to the house rather than
    /// to a person.
    pub person: Option<i64>,
    pub paired: i64,
    pub last_seen: i64,
}

/// The household's decision to let a dealer in.
#[derive(Debug, Clone, serde::Serialize)]
pub struct Consent {
    pub id: i64,
    pub dealer: String,
    pub scope: String,
    pub granted_by: Option<i64>,
    pub at: i64,
    /// Unix seconds; 0 means until revoked.
    pub until: i64,
    pub revoked_at: i64,
}

/// One step in the life of an automation or a suggested automation.
///
/// Rules are deliberately kept as documents in `config.db`; this is their operational record in
/// the append-only history database.  Keeping the two separate means an export remains compact,
/// while an installer can still answer the important questions: *why was this proposed, what did
/// the verifier find, who approved it, and did it actually run?*
#[derive(Debug, Clone, serde::Serialize)]
pub struct AutomationAudit {
    pub id: i64,
    pub at: i64,
    /// `discovered`, `proposed`, `verified`, `refused`, `reviewed`, `accepted`, `activated`,
    /// `changed`, `disabled`, `removed`, or `ran`.
    pub phase: String,
    /// `miner`, `assistant`, `ui`, `reviewer`, or `runtime`.
    pub source: String,
    pub automation: Option<AutomationId>,
    pub suggestion: Option<i64>,
    pub name: String,
    /// A compact machine-readable result such as `ok`, `advisory`, or `refused`.
    pub outcome: String,
    /// Structured evidence, replay, validation and caller context. Never interpreted when read
    /// back, so the trail stays useful as the verifier grows new fields.
    pub detail: Value,
}

impl Store {
    /// Open (or create) the three files in `dir`.
    pub fn open(dir: &Path) -> Result<Self> {
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
        let store = Store {
            config: Connection::open(dir.join("config.db"))?,
            state: Connection::open(dir.join("state.db"))?,
            history: Connection::open(dir.join("history.db"))?,
        };
        store.migrate()?;
        Ok(store)
    }

    /// An in-memory store, for tests.
    pub fn memory() -> Result<Self> {
        let store = Store {
            config: Connection::open_in_memory()?,
            state: Connection::open_in_memory()?,
            history: Connection::open_in_memory()?,
        };
        store.migrate()?;
        Ok(store)
    }

    /// Take a transactionally consistent, in-memory copy for one isolated test session.
    ///
    /// A test needs the same approved notes, conversation context and history as the live house,
    /// but must never write any of them back. SQLite's online backup API copies each database
    /// while the live connection remains usable; dropping the returned `Store` destroys every
    /// write the session made.
    pub(crate) fn fork_for_test(&self) -> Result<Self> {
        fn copy(from: &Connection, to: &mut Connection) -> Result<()> {
            rusqlite::backup::Backup::new(from, to)?.run_to_completion(
                128,
                std::time::Duration::from_millis(1),
                None,
            )?;
            Ok(())
        }

        let mut fork = Store::memory()?;
        copy(&self.config, &mut fork.config)?;
        copy(&self.state, &mut fork.state)?;
        copy(&self.history, &mut fork.history)?;
        Ok(fork)
    }

    fn migrate(&self) -> Result<()> {
        // WAL everywhere: the history writer must never block a config read, and a power cut
        // mid-write should cost the last event, not the file.
        for c in [&self.config, &self.state, &self.history] {
            c.pragma_update(None, "journal_mode", "WAL")?;
            c.pragma_update(None, "synchronous", "NORMAL")?;
        }

        self.config.execute_batch(
            "CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             -- The project is one JSON document rather than a dozen tables. It is small, it
             -- is always read whole, and this way an export is a file you can read and diff.
             -- ponytail: normalize it when someone needs to query devices in SQL.
             CREATE TABLE IF NOT EXISTS project (id INTEGER PRIMARY KEY CHECK (id = 1),
                                                 doc TEXT NOT NULL);
             -- Live assistant conversations. Operational continuity rather than house truth:
             -- kept outside the project document, durable across process restarts, and removed
             -- only when a client deliberately clears the conversation.
             CREATE TABLE IF NOT EXISTS conversations (
                 id TEXT PRIMARY KEY,
                 doc TEXT NOT NULL,
                 updated INTEGER NOT NULL);
             -- Reviewed, executable phrase bindings. The raw evidence remains in history.db;
             -- this compact active/shadow state belongs in the backup artifact so a restart does
             -- not make the house relearn movie-time wording from scratch.
             CREATE TABLE IF NOT EXISTS learned_intents (
                 id INTEGER PRIMARY KEY AUTOINCREMENT,
                 fingerprint TEXT NOT NULL UNIQUE,
                 doc TEXT NOT NULL,
                 status TEXT NOT NULL,
                 updated INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS automations (id INTEGER PRIMARY KEY, doc TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS drivers (
                 driver_id TEXT PRIMARY KEY,
                 version   TEXT NOT NULL,
                 origin    TEXT NOT NULL,
                 path      TEXT);
             -- Mined suggestions. In `config.db` rather than `history.db` because a dismissal
             -- is a decision the household made, and losing it means being asked the same
             -- question again — so it belongs in the file that gets backed up.
             CREATE TABLE IF NOT EXISTS suggestions (
                 id      INTEGER PRIMARY KEY,
                 -- What the miner would build. Stable across runs, so re-mining recognizes a
                 -- suggestion it has already made rather than proposing a duplicate.
                 fingerprint TEXT NOT NULL UNIQUE,
                 doc     TEXT NOT NULL,
                 status  TEXT NOT NULL,
                 -- Unix seconds a snooze expires at; 0 for every other status.
                 until   INTEGER NOT NULL DEFAULT 0,
                 -- What the reviewing model decided: `pending` until it has looked.
                 -- Nothing is put to the household while this says `pending`.
                 review  TEXT NOT NULL DEFAULT 'pending',
                 -- Why, in a sentence, and when. A rejection's reason is the most useful
                 -- signal there is for tuning a detector, so it is kept rather than dropped.
                 review_notes TEXT NOT NULL DEFAULT '',
                 reviewed_at  INTEGER NOT NULL DEFAULT 0);

             -- Things the assistant has worked out about a graph object and would like to remember.
             --
             -- Prose, and therefore the one channel in this system where a model could smuggle
             -- behavior past the verification a routine gets: \"always turn the hall light off
             -- at midnight\" written as a note is a routine in a disguise that nothing measures
             -- and nobody approved. So a note goes through the same review gate as a routine,
             -- and `memory::propose` refuses instruction-shaped prose outright.
             --
             -- In `config.db` with the suggestions for the same reason they are: an approved note
             -- changes what the house believes about itself, and losing it is losing something a
             -- household agreed to.
             CREATE TABLE IF NOT EXISTS notes (
                 id     INTEGER PRIMARY KEY,
                 at     INTEGER NOT NULL,
                 -- Historic name: a legacy room's stable key or a current graph subject id.
                 room   TEXT NOT NULL,
                 note   TEXT NOT NULL,
                 -- Why the assistant thinks so, for a reviewer to weigh. Never shown as fact.
                 because TEXT NOT NULL DEFAULT '',
                 -- Where it came from: `assistant` today. Installer notes are not in this table
                 -- at all — they are in the project, where somebody typed them.
                 source TEXT NOT NULL DEFAULT 'assistant',
                 -- `pending` until something has looked at it. Nothing is believed while it says
                 -- pending, which is the whole point of the gate.
                 review TEXT NOT NULL DEFAULT 'pending',
                 review_notes TEXT NOT NULL DEFAULT '',
                 reviewed_at  INTEGER NOT NULL DEFAULT 0,
                 -- Normalized text, so the same thought arriving twice is recognized rather than
                 -- accumulating. Unique per target.
                 fingerprint TEXT NOT NULL,
                 UNIQUE (room, fingerprint));

             -- Configuration a driver owns and core does not understand: a Zigbee network key,
             -- a Z-Wave node database. In config.db rather than state.db because losing it is
             -- not a nuisance, it is a mesh nobody can rejoin — every securely-included device
             -- would need pairing again, on foot, with the DSK label.
             --
             -- Scoped to (driver, device) rather than to the driver alone: a project may run
             -- two Zigbee networks, and two network keys in one row is how you end up with a
             -- restore that rejoins neither.
             CREATE TABLE IF NOT EXISTS driver_config (
                 driver_id TEXT NOT NULL,
                 device    INTEGER NOT NULL,
                 doc       TEXT NOT NULL,
                 updated   INTEGER NOT NULL,
                 PRIMARY KEY (driver_id, device));

             -- A scan or a photograph of a paper plan, to trace over. In `config.db` because it is
             -- part of the drawing and a restore without it is a restore that lost half of what
             -- somebody was in the middle of doing; in a row of its own rather than in the project
             -- document because that document is rewritten whole after every request that changes
             -- anything, and a two-megabyte photograph does not belong on the path of pressing a
             -- light switch.
             --
             -- One row, forced by the CHECK, for the reason `Underlay` gives: a building traces
             -- one picture at a time, and a table free to hold eight is an export that carries
             -- eight long after the last wall was drawn.
             --
             -- `mime` is what the bytes were sniffed to be and never what the uploader claimed —
             -- see `save_underlay`. It is stored rather than re-derived on every read only so that
             -- a format added later does not have to re-open every row to say what it is.
             CREATE TABLE IF NOT EXISTS underlay (id INTEGER PRIMARY KEY CHECK (id = 1),
                                                  mime  TEXT NOT NULL,
                                                  bytes BLOB NOT NULL);

             -- A photograph of a room, drawn behind it on the screens people live with.
             --
             -- Beside the underlay and for the same reasons: bytes do not belong in the project
             -- document, which is polled whole by every screen in the house and re-serialised on
             -- every save. Keyed by room, because unlike the underlay there is one per room and a
             -- house may have twelve.
             --
             -- Deliberately *not* mirrored by a flag on the room. A field claiming this room has
             -- a picture is a second copy of a fact, and the two drift the first time a restore
             -- brings back a project without the config it was saved beside. A screen asks for
             -- the picture and hides the element if it does not come, which is what an <img> does
             -- by itself.
             CREATE TABLE IF NOT EXISTS room_background (room  INTEGER PRIMARY KEY,
                                                         mime  TEXT NOT NULL,
                                                         bytes BLOB NOT NULL);

             -- Who lives here. In `config.db` because a restore that brings back the house
             -- without the people brings back a house that cannot tell who is asking, and
             -- every habit the history has learned is suddenly nobody's.
             --
             -- `email` is only for remote access and is blank for somebody who never leaves
             -- the LAN — a child with a bedroom panel is a person here without an account
             -- anywhere. The unique index is partial for exactly that reason: several people
             -- may have no email, and none may share one.
             CREATE TABLE IF NOT EXISTS people (
                 id       INTEGER PRIMARY KEY AUTOINCREMENT,
                 name     TEXT NOT NULL,
                 email    TEXT NOT NULL DEFAULT '',
                 -- `owner`, `resident`, `guest`. Owners may pair, grant dealer access and
                 -- manage other people; residents may drive the house; guests are scoped by
                 -- whoever invited them.
                 role     TEXT NOT NULL DEFAULT 'resident',
                 created  INTEGER NOT NULL,
                 -- Remote access for this person: '' never granted, `active`, or `revoked`.
                 -- Kept here rather than only in the cloud so the controller stays the
                 -- authority on who may reach it — revoking works with the uplink down.
                 remote    TEXT NOT NULL DEFAULT '',
                 remote_at INTEGER NOT NULL DEFAULT 0);
             CREATE UNIQUE INDEX IF NOT EXISTS people_email
                 ON people(email) WHERE email <> '';

             -- Door/alarm credentials belong to people, not phones and not panels. The value is
             -- write-only at the API boundary and this table is part of config.db for the same
             -- reason driver pairing keys are: a restore without it silently locks people out.
             CREATE TABLE IF NOT EXISTS access_codes (
                 id            INTEGER PRIMARY KEY AUTOINCREMENT,
                 person        INTEGER NOT NULL REFERENCES people(id) ON DELETE CASCADE,
                 label         TEXT NOT NULL,
                 code          TEXT NOT NULL,
                 kind          TEXT NOT NULL DEFAULT 'permanent',
                 digits        INTEGER NOT NULL,
                 valid_from    INTEGER NOT NULL DEFAULT 0,
                 valid_until   INTEGER NOT NULL DEFAULT 0,
                 rotation_days INTEGER NOT NULL DEFAULT 0,
                 rotate_at     INTEGER NOT NULL DEFAULT 0,
                 created       INTEGER NOT NULL,
                 updated       INTEGER NOT NULL);

             -- Desired state rather than a copy of what a panel last reported. `desired = 0`
             -- retains a failed removal so losing connectivity cannot turn a removal request
             -- into a green checkmark. A successful removal deletes the row.
             CREATE TABLE IF NOT EXISTS access_code_assignments (
                 code       INTEGER NOT NULL REFERENCES access_codes(id) ON DELETE CASCADE,
                 panel      INTEGER NOT NULL,
                 desired    INTEGER NOT NULL DEFAULT 1,
                 status     TEXT NOT NULL DEFAULT 'pending',
                 detail     TEXT NOT NULL DEFAULT '',
                 applied_at INTEGER NOT NULL DEFAULT 0,
                 updated    INTEGER NOT NULL,
                 PRIMARY KEY (code, panel));

             -- A phone, tablet or panel that has been paired, and its pinned public key.
             --
             -- A peer is a *device*, and `person` is who is holding it — they are not the same
             -- thing and collapsing them is how the kitchen tablet makes every suggestion
             -- belong to whoever set it up. A shared panel legitimately has no person.
             CREATE TABLE IF NOT EXISTS peers (
                 fingerprint TEXT PRIMARY KEY,
                 pubkey      TEXT NOT NULL,
                 label       TEXT NOT NULL DEFAULT '',
                 person      INTEGER REFERENCES people(id) ON DELETE SET NULL,
                 paired      INTEGER NOT NULL,
                 last_seen   INTEGER NOT NULL DEFAULT 0);

             -- A pairing PIN, waiting to be used. One row per open attempt.
             --
             -- On disk rather than in memory so a controller restarted mid-pairing does not
             -- silently invalidate the number somebody is looking at on screen. They are
             -- short-lived and deleted the moment they are used — see `take_pairing`.
             CREATE TABLE IF NOT EXISTS pairings (
                 pin     TEXT PRIMARY KEY,
                 expires INTEGER NOT NULL,
                 person  INTEGER REFERENCES people(id) ON DELETE CASCADE,
                 label   TEXT NOT NULL DEFAULT '');

             -- Owner consent for a dealer to reach this house. Recorded here and never in the
             -- cloud: the cloud says a technician works for a company, the household says
             -- whether that company may come in, and those are different claims that must not
             -- be answerable by the same party.
             CREATE TABLE IF NOT EXISTS consents (
                 id         INTEGER PRIMARY KEY AUTOINCREMENT,
                 dealer     TEXT NOT NULL,
                 scope      TEXT NOT NULL DEFAULT '',
                 granted_by INTEGER REFERENCES people(id) ON DELETE SET NULL,
                 at         INTEGER NOT NULL,
                 -- Unix seconds; 0 means until somebody revokes it.
                 until      INTEGER NOT NULL DEFAULT 0,
                 revoked_at INTEGER NOT NULL DEFAULT 0);
",
        )?;

        // A schema-2 file has the suggestions table without the review columns. Everything in it
        // is treated as unreviewed, which is the safe direction: those rows go to the reviewer
        // before anybody is asked about them.
        let suggestion_columns: Vec<String> = {
            let mut stmt = self.config.prepare("PRAGMA table_info(suggestions)")?;
            let rows = stmt.query_map([], |r| r.get::<_, String>(1))?;
            rows.collect::<std::result::Result<_, _>>()?
        };
        for (column, spec) in [
            ("review", "TEXT NOT NULL DEFAULT 'pending'"),
            ("review_notes", "TEXT NOT NULL DEFAULT ''"),
            ("reviewed_at", "INTEGER NOT NULL DEFAULT 0"),
        ] {
            if !suggestion_columns.iter().any(|c| c == column) {
                self.config.execute(
                    &format!("ALTER TABLE suggestions ADD COLUMN {column} {spec}"),
                    [],
                )?;
            }
        }

        self.state.execute_batch(
            "CREATE TABLE IF NOT EXISTS state (
                 binding INTEGER NOT NULL, key TEXT NOT NULL,
                 value TEXT NOT NULL, updated INTEGER NOT NULL,
                 PRIMARY KEY (binding, key));
             -- A driver's per-device memory: the level a bulb should return to, a bridge
             -- token. Lost state is a nuisance; lost config is a re-install.
             CREATE TABLE IF NOT EXISTS instances (device INTEGER PRIMARY KEY,
                                                   scratch TEXT NOT NULL);",
        )?;

        self.history.execute_batch(
            "CREATE TABLE IF NOT EXISTS events (
                 id INTEGER PRIMARY KEY AUTOINCREMENT,
                 at INTEGER NOT NULL,
                 binding INTEGER,
                 -- `state` a value moved | `fired` a rule ran | `event` something happened that
                 -- left nothing to read back. An `event` puts its name in `key` and its
                 -- arguments, when it has any, in `value` — so a press and a level change are
                 -- the same shape of row and the same shape of query.
                 kind TEXT NOT NULL,
                 key TEXT,
                 value TEXT,
                 -- `person` | `automation` | `device`. See `runtime::Cause` for why this is
                 -- not optional: mining that cannot tell a habit from a rule's own output
                 -- confirms its own suggestions forever.
                 cause TEXT,
                 -- Which rule, when one is responsible.
                 actor INTEGER);
             CREATE INDEX IF NOT EXISTS events_at ON events (at);
             CREATE INDEX IF NOT EXISTS events_binding ON events (binding, at);
             -- The miner asks for one binding's transitions to one value, so the value belongs
             -- in the index. Without it every detector is a scan of the whole table.
             CREATE INDEX IF NOT EXISTS events_lookup ON events (binding, key, value, at);

             -- What was *asked for*, as opposed to what changed.
             --
             -- History used to record only effects, and effects are the weaker half. When
             -- somebody says \"I'm freezing\" and the heat goes up, the setpoint change is a
             -- consequence; the sentence is the need. And a request that *failed* — \"turn on
             -- the porch light\" against a house with no porch light — changes nothing at all,
             -- so under an effects-only history the single clearest statement of what somebody
             -- wants the house to do left no trace whatsoever.
             --
             -- Same retention window as events, same aggregate-only rule on the way out.
             CREATE TABLE IF NOT EXISTS intents (
                 id INTEGER PRIMARY KEY AUTOINCREMENT,
                 at INTEGER NOT NULL,
                 -- How it arrived: `voice`, `ui`, `panel`.
                 surface TEXT NOT NULL,
                 room INTEGER,
                 -- What was said, when it was said out loud. Empty for a button.
                 said TEXT,
                 -- The tool that ran, and what it was aimed at.
                 tool TEXT,
                 target TEXT,
                 -- `ok`, or the refusal. A refusal is the interesting row.
                 outcome TEXT NOT NULL,
                 detail TEXT);
             CREATE INDEX IF NOT EXISTS intents_at ON intents (at);
             CREATE INDEX IF NOT EXISTS intents_outcome ON intents (outcome, at);

             -- One completed model-resolved turn. This is training/audit evidence, not active
             -- configuration, and follows the event history's retention lifecycle.
             CREATE TABLE IF NOT EXISTS resolution_journal (
                 id INTEGER PRIMARY KEY AUTOINCREMENT,
                 at INTEGER NOT NULL,
                 reviewed INTEGER NOT NULL DEFAULT 0,
                 fingerprint TEXT NOT NULL,
                 doc TEXT NOT NULL);
             CREATE INDEX IF NOT EXISTS resolutions_pending
                 ON resolution_journal(reviewed, at, id);
             CREATE INDEX IF NOT EXISTS resolutions_fingerprint
                 ON resolution_journal(fingerprint, at);

             -- A durable explanation of every automation decision. This is intentionally not a
             -- replacement for `events`: events are the raw house timeline; this table is the
             -- small, human-readable decision trail that joins a proposal to its review and its
             -- eventual execution.
             CREATE TABLE IF NOT EXISTS automation_audit (
                 id INTEGER PRIMARY KEY AUTOINCREMENT,
                 at INTEGER NOT NULL,
                 phase TEXT NOT NULL,
                 source TEXT NOT NULL,
                 automation INTEGER,
                 suggestion INTEGER,
                 name TEXT NOT NULL DEFAULT '',
                 outcome TEXT NOT NULL,
                 detail TEXT NOT NULL DEFAULT '{}');
             CREATE INDEX IF NOT EXISTS automation_audit_at ON automation_audit (at DESC, id DESC);
             CREATE INDEX IF NOT EXISTS automation_audit_rule ON automation_audit (automation, at DESC);
             CREATE INDEX IF NOT EXISTS automation_audit_suggestion ON automation_audit (suggestion, at DESC);",
        )?;

        // A file written by schema 1 has the table without the two provenance columns. Adding
        // them is the whole migration: the rows already there stay, with a NULL cause, and the
        // miner treats an unattributed change as one it cannot use rather than guessing that
        // an old row was a person.
        let columns: Vec<String> = {
            let mut stmt = self.history.prepare("PRAGMA table_info(events)")?;
            let rows = stmt.query_map([], |r| r.get::<_, String>(1))?;
            rows.collect::<std::result::Result<_, _>>()?
        };
        // `room` joins them on the same terms: a row about a room rather than about one of its
        // bindings. Which is why `binding` was already nullable — a room's resolved source is a
        // fact about the room, and filing it under whichever box happened to win would make
        // "what was the living room watching" a question about a device.
        //
        // In `events` rather than a table of its own so the house's history stays one thing: one
        // query for a feed, one retention window, one pipe in. A second table would have bought
        // a merge-and-sort in front of every reader.
        // `person` and `origin` join them on the same terms and for the same reason a `cause`
        // column exists at all: a row saying the porch light went on at 23:10 is a fact about the
        // house, and a row saying *Joey's phone, from the drive* turned it on is a fact about the
        // household. Text rather than a `people` row id — see `crate::runtime::By` for why — and
        // NULL rather than `''` for unattributed, so "nobody said" is one value to query for
        // instead of two.
        for (column, ty) in [
            ("cause", "TEXT"),
            ("actor", "INTEGER"),
            ("room", "INTEGER"),
            ("person", "TEXT"),
            ("origin", "TEXT"),
        ] {
            if !columns.iter().any(|c| c == column) {
                self.history
                    .execute(&format!("ALTER TABLE events ADD COLUMN {column} {ty}"), [])?;
            }
        }
        self.history
            .execute_batch("CREATE INDEX IF NOT EXISTS events_room ON events (room, at);")?;

        // The same two on `intents`, which records what was *asked for*. Both halves of the
        // history need them or neither does: a refused request — "turn on the porch light" in a
        // house with no porch light — writes an intent and no event, and that is exactly the row
        // somebody wants to know the author of.
        let intent_columns: Vec<String> = {
            let mut stmt = self.history.prepare("PRAGMA table_info(intents)")?;
            let rows = stmt.query_map([], |r| r.get::<_, String>(1))?;
            rows.collect::<std::result::Result<_, _>>()?
        };
        for column in ["person", "origin"] {
            if !intent_columns.iter().any(|c| c == column) {
                self.history
                    .execute(&format!("ALTER TABLE intents ADD COLUMN {column} TEXT"), [])?;
            }
        }

        let found: Option<i64> = self
            .config
            .query_row("SELECT value FROM meta WHERE key = 'schema'", [], |r| {
                r.get::<_, String>(0)
            })
            .optional()?
            .and_then(|s| s.parse().ok());

        match found {
            Some(v) if v > SCHEMA => anyhow::bail!(
                "this project was written by a newer Juno (schema {v}, this build reads {SCHEMA})"
            ),
            // An older file has just been brought forward by the statements above, all of
            // which are `IF NOT EXISTS` or a guarded `ALTER`. Recording the new version is
            // what stops the next open from trying again.
            _ => {
                self.config.execute(
                    "INSERT OR REPLACE INTO meta (key, value) VALUES ('schema', ?1)",
                    params![SCHEMA.to_string()],
                )?;
            }
        }
        Ok(())
    }

    // -- config ---------------------------------------------------------------------------

    /// Read a value from `config.db`'s `meta` table.
    ///
    /// For the handful of scalars that are neither project nor rule — when the household was last
    /// asked something, which is the kind of fact that has to survive a restart or the once-a-day
    /// promise becomes once-per-process.
    /// What somebody chose for each driver's logging, by driver id.
    ///
    /// In `meta` rather than in the project: it is a diagnostic setting for this controller,
    /// not a fact about the house, and a project exported from a box that was being debugged
    /// should not arrive somewhere else with a driver turned up to `trace`.
    pub fn driver_log_levels(&self) -> BTreeMap<String, String> {
        self.meta("driver_log_levels")
            .ok()
            .flatten()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default()
    }

    pub fn set_driver_log_levels(&self, levels: &BTreeMap<String, String>) -> Result<()> {
        self.set_meta("driver_log_levels", &serde_json::to_string(levels)?)
    }

    /// This controller's own name for itself, stable for the life of the installation.
    ///
    /// Not the house's name and not a device's: it identifies *this controller* to hardware that
    /// keeps a table of clients it has been paired with. A VIZIO issues one auth token per name
    /// and evicts the previous one when the same name pairs again — so a fixed constant compiled
    /// into a driver means two Juno controllers on one LAN quietly unpair each other, and it is
    /// this controller's identity that has to vary rather than the driver's.
    ///
    /// Written once and kept. It has to survive restarts for the same reason the token beside it
    /// does; a name regenerated at boot would re-pair every set on every start, which is the
    /// exact failure it exists to prevent.
    ///
    /// A UUID rather than the house's name, because it goes on the wire to third-party hardware:
    /// a name is somebody's business and "Smith Residence" appearing in a television's settings
    /// menu is not something a controller should decide on their behalf.
    pub fn install_id(&self) -> String {
        if let Ok(Some(id)) = self.meta("install_id")
            && !id.trim().is_empty()
        {
            return id;
        }
        let id = uuid::Uuid::new_v4().to_string();
        // A failed write is not worth refusing to set up a device over: the id is still usable
        // for this run, and the next start makes another. Pairing again is a nuisance; being
        // unable to pair at all is worse.
        let _ = self.set_meta("install_id", &id);
        id
    }

    pub fn meta(&self, key: &str) -> Result<Option<String>> {
        Ok(self
            .config
            .query_row("SELECT value FROM meta WHERE key = ?1", params![key], |r| {
                r.get(0)
            })
            .optional()?)
    }

    pub fn set_meta(&self, key: &str, value: &str) -> Result<()> {
        self.config.execute(
            "INSERT INTO meta (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    pub fn save_project(&self, project: &Project) -> Result<()> {
        let doc = serde_json::to_string(project)?;
        self.config.execute(
            "INSERT INTO project (id, doc) VALUES (1, ?1)
             ON CONFLICT(id) DO UPDATE SET doc = excluded.doc",
            params![doc],
        )?;
        Ok(())
    }

    pub fn save_scheduled_actions(
        &self,
        scheduled: &[crate::house::automation::ScheduledActions],
    ) -> Result<()> {
        self.set_meta("scheduled_actions", &serde_json::to_string(scheduled)?)
    }

    pub fn load_scheduled_actions(
        &self,
    ) -> Result<Vec<crate::house::automation::ScheduledActions>> {
        self.meta("scheduled_actions")?
            .map(|document| serde_json::from_str(&document).map_err(Into::into))
            .unwrap_or_else(|| Ok(Vec::new()))
    }

    pub fn save_scheduled_tasks(
        &self,
        tasks: &[crate::house::scheduled::ScheduledTask],
    ) -> Result<()> {
        self.set_meta("scheduled_tasks", &serde_json::to_string(tasks)?)
    }

    pub fn load_scheduled_tasks(&self) -> Result<Vec<crate::house::scheduled::ScheduledTask>> {
        self.meta("scheduled_tasks")?
            .map(|document| serde_json::from_str(&document).map_err(Into::into))
            .unwrap_or_else(|| Ok(Vec::new()))
    }

    pub fn save_sleep_preferences(
        &self,
        preferences: &crate::house::scheduled::SleepPreferences,
    ) -> Result<()> {
        self.set_meta(
            "sleep_timer_preferences",
            &serde_json::to_string(preferences)?,
        )
    }

    pub fn load_sleep_preferences(&self) -> Result<crate::house::scheduled::SleepPreferences> {
        self.meta("sleep_timer_preferences")?
            .map(|document| serde_json::from_str(&document).map_err(Into::into))
            .unwrap_or_else(|| Ok(crate::house::scheduled::SleepPreferences::default()))
    }

    pub fn load_project(&self) -> Result<Option<Project>> {
        let doc: Option<String> = self
            .config
            .query_row("SELECT doc FROM project WHERE id = 1", [], |r| r.get(0))
            .optional()?;
        match doc {
            None => Ok(None),
            Some(d) => Ok(Some(serde_json::from_str(&d)?)),
        }
    }

    pub fn conversation(
        &self,
        id: &str,
    ) -> Result<Option<crate::house::conversation::Conversation>> {
        let doc: Option<String> = self
            .config
            .query_row(
                "SELECT doc FROM conversations WHERE id = ?1",
                params![id],
                |row| row.get(0),
            )
            .optional()?;
        doc.map(|document| serde_json::from_str(&document).map_err(Into::into))
            .transpose()
    }

    /// Every retained assistant conversation, newest first.
    ///
    /// This is an explicit management read used by the command tester. Prompt construction still
    /// reads one named conversation through [`Self::conversation`], so listing cannot accidentally
    /// turn every client's transcript into context for another client.
    pub fn conversations(&self) -> Result<Vec<crate::house::conversation::Conversation>> {
        let mut statement = self
            .config
            .prepare("SELECT doc FROM conversations ORDER BY updated DESC, id ASC")?;
        let documents = statement
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        documents
            .into_iter()
            .map(|document| serde_json::from_str(&document).map_err(Into::into))
            .collect()
    }

    pub fn save_conversation(
        &self,
        conversation: &crate::house::conversation::Conversation,
    ) -> Result<()> {
        let doc = serde_json::to_string(conversation)?;
        self.config.execute(
            "INSERT INTO conversations (id, doc, updated) VALUES (?1, ?2, ?3)
             ON CONFLICT(id) DO UPDATE SET doc = excluded.doc, updated = excluded.updated",
            params![conversation.id, doc, conversation.updated_at],
        )?;
        Ok(())
    }

    pub fn forget_conversation(&self, id: &str) -> Result<bool> {
        Ok(self
            .config
            .execute("DELETE FROM conversations WHERE id = ?1", params![id])?
            > 0)
    }

    // -- learned spoken intents -----------------------------------------------------------

    pub fn learned_intents(
        &self,
    ) -> Result<Vec<crate::house::learned_intent::LearnedIntent>> {
        let mut statement = self
            .config
            .prepare("SELECT doc FROM learned_intents ORDER BY updated DESC, id DESC")?;
        let documents = statement
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        documents
            .into_iter()
            .map(|document| serde_json::from_str(&document).map_err(Into::into))
            .collect()
    }

    pub fn learned_intent(
        &self,
        id: i64,
    ) -> Result<Option<crate::house::learned_intent::LearnedIntent>> {
        let document: Option<String> = self
            .config
            .query_row(
                "SELECT doc FROM learned_intents WHERE id = ?1",
                params![id],
                |row| row.get(0),
            )
            .optional()?;
        document
            .map(|document| serde_json::from_str(&document).map_err(Into::into))
            .transpose()
    }

    fn save_learned_intent(
        &self,
        intent: &mut crate::house::learned_intent::LearnedIntent,
    ) -> Result<()> {
        let document = serde_json::to_string(intent)?;
        self.config.execute(
            "INSERT INTO learned_intents (fingerprint, doc, status, updated)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(fingerprint) DO UPDATE SET
                 doc = excluded.doc, status = excluded.status, updated = excluded.updated",
            params![intent.fingerprint, document, intent.status, intent.updated_at],
        )?;
        if intent.id == 0 {
            intent.id = self.config.query_row(
                "SELECT id FROM learned_intents WHERE fingerprint = ?1",
                params![intent.fingerprint],
                |row| row.get(0),
            )?;
            let document = serde_json::to_string(intent)?;
            self.config.execute(
                "UPDATE learned_intents SET doc = ?2 WHERE id = ?1",
                params![intent.id, document],
            )?;
        }
        Ok(())
    }

    fn observe_learned_phrase(
        &self,
        intent: &mut crate::house::learned_intent::LearnedIntent,
        said: &str,
        hit: bool,
        now: i64,
    ) -> Result<()> {
        use crate::house::learned_intent::{LearnedPhrase, normalize_phrase};
        let normalized = normalize_phrase(said);
        if normalized.is_empty() {
            return Ok(());
        }
        if hit {
            intent.rejected_phrases.retain(|phrase| phrase != &normalized);
            if let Some(phrase) = intent
                .phrases
                .iter_mut()
                .find(|phrase| phrase.normalized == normalized)
            {
                phrase.hits = phrase.hits.saturating_add(1);
            } else {
                intent.phrases.push(LearnedPhrase {
                    text: said.trim().to_string(),
                    normalized,
                    hits: 1,
                    misses: 0,
                });
            }
            intent.support = intent.support.saturating_add(1);
            intent.shadow_hits = intent.shadow_hits.saturating_add(1);
        } else {
            if let Some(phrase) = intent
                .phrases
                .iter_mut()
                .find(|phrase| phrase.normalized == normalized)
            {
                phrase.misses = phrase.misses.saturating_add(1);
            }
            if !intent.rejected_phrases.contains(&normalized) {
                intent.rejected_phrases.push(normalized);
            }
            intent.shadow_misses = intent.shadow_misses.saturating_add(1);
        }
        intent.status = if intent.phrases.iter().any(|phrase| phrase.active()) {
            "active".into()
        } else {
            "shadow".into()
        };
        intent.updated_at = now;
        self.save_learned_intent(intent)
    }

    pub fn match_learned_intent(
        &self,
        said: &str,
        context: &crate::house::learned_intent::ResolutionContext,
        project_fingerprint: &str,
    ) -> Result<(
        Option<crate::house::learned_intent::LearnedIntent>,
        Option<(crate::house::learned_intent::LearnedIntent, f64)>,
    )> {
        use crate::house::learned_intent::{normalize_phrase, phrase_similarity};
        let normalized = normalize_phrase(said);
        let mut active = None;
        let mut shadow: Option<(crate::house::learned_intent::LearnedIntent, f64)> = None;
        for intent in self.learned_intents()? {
            if !intent.context_matches(context, project_fingerprint)
                || intent.rejected_phrases.contains(&normalized)
            {
                continue;
            }
            for phrase in &intent.phrases {
                if phrase.normalized == normalized && phrase.active() {
                    active = Some(intent.clone());
                    break;
                }
                let score = phrase_similarity(&phrase.normalized, &normalized);
                if score >= 0.66 && shadow.as_ref().is_none_or(|(_, best)| score > *best) {
                    shadow = Some((intent.clone(), score));
                }
            }
            if active.is_some() {
                break;
            }
        }
        Ok((active, shadow))
    }

    pub fn mark_learned_intent_used(&self, id: i64, now: i64) -> Result<()> {
        let Some(mut intent) = self.learned_intent(id)? else {
            return Ok(());
        };
        intent.last_used_at = now;
        intent.updated_at = now;
        self.save_learned_intent(&mut intent)
    }

    pub fn forget_learned_intent(&self, id: i64) -> Result<bool> {
        Ok(self
            .config
            .execute("DELETE FROM learned_intents WHERE id = ?1", params![id])?
            > 0)
    }

    pub fn resolution(
        &self,
        id: i64,
    ) -> Result<Option<crate::house::learned_intent::ResolutionRecord>> {
        let document: Option<String> = self
            .history
            .query_row(
                "SELECT doc FROM resolution_journal WHERE id = ?1",
                params![id],
                |row| row.get(0),
            )
            .optional()?;
        document
            .map(|document| serde_json::from_str(&document).map_err(Into::into))
            .transpose()
    }

    fn save_resolution_document(
        &self,
        record: &crate::house::learned_intent::ResolutionRecord,
    ) -> Result<()> {
        self.history.execute(
            "UPDATE resolution_journal SET reviewed = ?2, fingerprint = ?3, doc = ?4
             WHERE id = ?1",
            params![
                record.id,
                i64::from(record.reviewed),
                crate::house::learned_intent::fingerprint(&Value::Array(record.calls.clone())),
                serde_json::to_string(record)?,
            ],
        )?;
        Ok(())
    }

    pub fn record_resolution(
        &self,
        mut record: crate::house::learned_intent::ResolutionRecord,
    ) -> Result<crate::house::learned_intent::ResolutionRecord> {
        use crate::house::learned_intent::safe_calls;
        if record.at == 0 {
            record.at = crate::house::automation::unix_now();
        }
        let call_fingerprint = crate::house::learned_intent::fingerprint(&Value::Array(
            record.calls.clone(),
        ));
        let document = serde_json::to_string(&record)?;
        self.history.execute(
            "INSERT INTO resolution_journal (at, reviewed, fingerprint, doc)
             VALUES (?1, ?2, ?3, ?4)",
            params![record.at, i64::from(record.reviewed), call_fingerprint, document],
        )?;
        record.id = self.history.last_insert_rowid();

        if let Some(candidate) = record.shadow_candidate
            && let Some(mut intent) = self.learned_intent(candidate)?
        {
            let agrees = record.cacheable
                && record.context.standalone
                && safe_calls(&record.calls)
                && intent.context_matches(&record.context, &record.project_fingerprint)
                && intent.calls == record.calls;
            self.observe_learned_phrase(&mut intent, &record.said, agrees, record.at)?;
            record.reviewed = true;
        }
        self.save_resolution_document(&record)?;
        Ok(record)
    }

    pub fn pending_resolutions(
        &self,
        limit: usize,
    ) -> Result<Vec<crate::house::learned_intent::ResolutionRecord>> {
        let mut statement = self.history.prepare(
            "SELECT doc FROM resolution_journal WHERE reviewed = 0 ORDER BY at, id LIMIT ?1",
        )?;
        let documents = statement
            .query_map(params![limit.clamp(1, 100) as i64], |row| {
                row.get::<_, String>(0)
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        documents
            .into_iter()
            .map(|document| serde_json::from_str(&document).map_err(Into::into))
            .collect()
    }

    /// Resolution evidence contains the person's original words and follows the same retention
    /// window as the request journal. Compiled intents are separate, manageable configuration.
    pub fn prune_resolutions_before(&self, cutoff: i64) -> Result<usize> {
        Ok(self.history.execute(
            "DELETE FROM resolution_journal WHERE at < ?1",
            params![cutoff],
        )?)
    }

    pub fn review_resolution(
        &self,
        review: &crate::house::learned_intent::ResolutionReview,
    ) -> Result<Option<crate::house::learned_intent::LearnedIntent>> {
        use crate::house::learned_intent::{
            LearnedConditions, LearnedIntent, fingerprint, safe_calls,
        };
        let Some(mut record) = self.resolution(review.resolution)? else {
            return Ok(None);
        };
        if record.reviewed {
            return Ok(None);
        }
        // Claim once before changing learned state. HTTP retries (or two background workers
        // during a rolling restart) must not turn one observation into the three votes needed
        // for activation.
        let claimed = self.history.execute(
            "UPDATE resolution_journal SET reviewed = 1 WHERE id = ?1 AND reviewed = 0",
            params![record.id],
        )?;
        if claimed == 0 {
            return Ok(None);
        }
        record.reviewed = true;
        if !review.cacheable
            || !record.cacheable
            || !record.context.standalone
            || !safe_calls(&record.calls)
        {
            self.save_resolution_document(&record)?;
            return Ok(None);
        }

        let conditions = LearnedConditions {
            room: review
                .room_sensitive
                .then(|| record.context.room.clone()),
            person: review
                .person_sensitive
                .then(|| record.context.person.clone()),
            daypart: review
                .daypart_sensitive
                .then(|| record.context.daypart.clone()),
            project_fingerprint: record.project_fingerprint.clone(),
        };
        let identity = serde_json::json!({
            "calls": record.calls,
            "conditions": conditions,
        });
        let learned_fingerprint = fingerprint(&identity);
        let mut intent = self
            .learned_intents()?
            .into_iter()
            .find(|intent| intent.fingerprint == learned_fingerprint)
            .unwrap_or_else(|| LearnedIntent {
                fingerprint: learned_fingerprint,
                status: "shadow".into(),
                conditions: conditions.clone(),
                calls: record.calls.clone(),
                created_at: record.at,
                updated_at: record.at,
                review_reason: review.reason.chars().take(500).collect(),
                ..LearnedIntent::default()
            });
        self.observe_learned_phrase(&mut intent, &record.said, true, record.at)?;
        self.save_resolution_document(&record)?;
        Ok(Some(intent))
    }

    /// What these bytes actually are, or `None` for anything this will not serve back.
    ///
    /// **The whole trust boundary is this function.** The controller has no auth and answers every
    /// request with `Access-Control-Allow-Origin: *`, and the underlay is the one thing it hands
    /// back to a browser as raw bytes on its own origin — the origin holding the pairing keys. An
    /// SVG or an HTML file stored under a claimed `image/png` and served back is stored XSS there,
    /// reachable by anything on the LAN that can talk somebody's browser into opening a URL.
    ///
    /// So the format is read out of the bytes and the caller's opinion is never asked for. That is
    /// why `save_underlay` takes no mime: a parameter that must be ignored is one that eventually
    /// is not, and the signature is a cheaper guarantee than a comment saying so.
    ///
    /// Two magic numbers, not a library. An `image` crate here would decode a hostile file to find
    /// out what it is, which is a much larger attack surface than the eight bytes that answer the
    /// question — and nothing in core ever looks *inside* the picture. GIF and WebP are left out
    /// because no CAD tool exports them; add a pair of bytes when one does.
    pub fn sniff_image(bytes: &[u8]) -> Option<&'static str> {
        // The signature is checked *and then something after it*, because a prefix is not a format.
        // `\x89PNG\r\n\x1a\n<svg onload=…>` is eight bytes of PNG followed by a script, and a bare
        // `starts_with` called it a PNG and stored it — served back afterwards from core's own
        // origin, the one holding every pairing key. `nosniff` is what stopped that being stored
        // XSS, and one header is too thin a thing to be the whole defense.
        //
        // A PNG's first chunk is always `IHDR`, at a fixed offset, and it is always 13 bytes long.
        // A JPEG's SOI is followed by a marker, which always begins `\xFF` and is never `\xFF\x00`
        // (that is a stuffed byte inside entropy-coded data, not a marker). Neither is a decode —
        // this is not the place to learn what a corrupt image is, and a browser refusing to draw a
        // truncated photograph is a different problem from core storing a script.
        const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";
        if bytes.starts_with(PNG) {
            let ihdr = bytes.get(PNG.len()..PNG.len() + 8)?;
            (ihdr == b"\x00\x00\x00\x0dIHDR").then_some("image/png")
        } else if bytes.starts_with(b"\xFF\xD8\xFF") {
            // The third byte is the first marker's type; `\xFF\xD8\xFF\x00` is not a JPEG.
            (bytes.get(3).copied()? != 0x00).then_some("image/jpeg")
        } else {
            None
        }
    }

    /// The most a scan may be. A phone photograph of an A1 sheet with room to spare, and anything
    /// past it is a file somebody meant to resize.
    ///
    /// Here rather than at the route because the route is not the only way in: an archive carries
    /// `underlay.png` too, and a deflated run of zeros is a thousand times its size in the zip — so
    /// a 60 kB `.junoproj` posted at an endpoint with no auth and `Access-Control-Allow-Origin: *`
    /// would otherwise put sixty megabytes in `config.db`, served whole on every GET and re-zipped
    /// by every export. One constant, so the two doors cannot drift apart.
    pub const MAX_UNDERLAY: usize = 8 * 1024 * 1024;

    /// Keep the picture somebody is tracing over, and say what it turned out to be.
    ///
    /// Refuses rather than storing anything it cannot name — see [`Self::sniff_image`]. The size cap
    /// is not enforced here: it belongs where the bytes arrive, so that the request carrying them
    /// can still be refused with a sentence rather than silently doing nothing.
    pub fn save_underlay(&self, bytes: &[u8]) -> Result<&'static str> {
        let Some(mime) = Self::sniff_image(bytes) else {
            anyhow::bail!("that is not a PNG or a JPEG");
        };
        self.config.execute(
            "INSERT INTO underlay (id, mime, bytes) VALUES (1, ?1, ?2)
             ON CONFLICT(id) DO UPDATE SET mime = excluded.mime, bytes = excluded.bytes",
            params![mime, bytes],
        )?;
        Ok(mime)
    }

    pub fn load_underlay(&self) -> Result<Option<(String, Vec<u8>)>> {
        Ok(self
            .config
            .query_row("SELECT mime, bytes FROM underlay WHERE id = 1", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .optional()?)
    }

    pub fn clear_underlay(&self) -> Result<()> {
        self.config
            .execute("DELETE FROM underlay WHERE id = 1", [])?;
        Ok(())
    }

    /// The most one room's photograph may be.
    ///
    /// Smaller than an underlay, and for the opposite reason: a plan is traced from its lines and
    /// wants detail, a background is drawn behind text at a couple of metres and wants none. Four
    /// megabytes is a phone photograph straight off the camera roll, which is what somebody will
    /// actually pick — and twelve rooms of them is a config file still small enough to export.
    pub const MAX_BACKGROUND: usize = 4 * 1024 * 1024;

    /// Keep the picture drawn behind one room, and say what it turned out to be.
    ///
    /// Refuses anything it cannot name, exactly like [`Self::save_underlay`]: these bytes are
    /// served back from core's own origin, so the stored type has to be sniffed rather than
    /// believed.
    pub fn save_room_background(&self, room: u32, bytes: &[u8]) -> Result<&'static str> {
        let Some(mime) = Self::sniff_image(bytes) else {
            anyhow::bail!("that is not a PNG or a JPEG");
        };
        self.config.execute(
            "INSERT INTO room_background (room, mime, bytes) VALUES (?1, ?2, ?3)
             ON CONFLICT(room) DO UPDATE SET mime = excluded.mime, bytes = excluded.bytes",
            params![room, mime, bytes],
        )?;
        Ok(mime)
    }

    pub fn load_room_background(&self, room: u32) -> Result<Option<(String, Vec<u8>)>> {
        Ok(self
            .config
            .query_row(
                "SELECT mime, bytes FROM room_background WHERE room = ?1",
                params![room],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
    }

    pub fn clear_room_background(&self, room: u32) -> Result<()> {
        self.config
            .execute("DELETE FROM room_background WHERE room = ?1", params![room])?;
        Ok(())
    }

    /// Replace the whole set. Wrapped in a transaction so a crash mid-write cannot leave a
    /// house with half its rules.
    pub fn save_automations(&self, list: &[Automation]) -> Result<()> {
        self.config.execute_batch("BEGIN IMMEDIATE")?;
        let result = (|| -> Result<()> {
            self.config.execute("DELETE FROM automations", [])?;
            for a in list {
                self.config.execute(
                    "INSERT INTO automations (id, doc) VALUES (?1, ?2)",
                    params![a.id, serde_json::to_string(a)?],
                )?;
            }
            Ok(())
        })();
        match result {
            Ok(()) => self.config.execute_batch("COMMIT")?,
            Err(e) => {
                let _ = self.config.execute_batch("ROLLBACK");
                return Err(e);
            }
        }
        Ok(())
    }

    pub fn load_automations(&self) -> Result<Vec<Automation>> {
        let mut stmt = self
            .config
            .prepare("SELECT doc FROM automations ORDER BY id")?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(serde_json::from_str(&row?)?);
        }
        Ok(out)
    }

    /// Which driver packages are installed, so they can be reloaded at start-up.
    pub fn save_driver(
        &self,
        driver_id: &str,
        version: &str,
        origin: &str,
        path: Option<&str>,
    ) -> Result<()> {
        self.config.execute(
            "INSERT INTO drivers (driver_id, version, origin, path) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(driver_id) DO UPDATE SET
               version = excluded.version, origin = excluded.origin, path = excluded.path",
            params![driver_id, version, origin, path],
        )?;
        Ok(())
    }

    pub fn installed_drivers(&self) -> Result<Vec<(String, String, String, Option<String>)>> {
        let mut stmt = self
            .config
            .prepare("SELECT driver_id, version, origin, path FROM drivers ORDER BY driver_id")?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    pub fn forget_driver(&self, driver_id: &str) -> Result<()> {
        self.config.execute(
            "DELETE FROM drivers WHERE driver_id = ?1",
            params![driver_id],
        )?;
        Ok(())
    }

    // -- state ----------------------------------------------------------------------------

    pub fn save_state(&self, state: &BTreeMap<BindingId, Args>) -> Result<()> {
        let now = unix_now();
        for (binding, values) in state {
            for (key, value) in values {
                self.state.execute(
                    "INSERT INTO state (binding, key, value, updated) VALUES (?1, ?2, ?3, ?4)
                     ON CONFLICT(binding, key) DO UPDATE SET
                       value = excluded.value, updated = excluded.updated",
                    params![binding, key, value.to_string(), now],
                )?;
            }
        }
        Ok(())
    }

    pub fn load_state(&self) -> Result<BTreeMap<BindingId, Args>> {
        let mut stmt = self
            .state
            .prepare("SELECT binding, key, value FROM state")?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, u32>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?;
        let mut out: BTreeMap<BindingId, Args> = BTreeMap::new();
        for row in rows {
            let (binding, key, value) = row?;
            let parsed: Value = serde_json::from_str(&value).unwrap_or(Value::Null);
            out.entry(binding).or_default().insert(key, parsed);
        }
        Ok(out)
    }

    pub fn save_scratch(&self, device: DeviceId, scratch: &BTreeMap<String, Value>) -> Result<()> {
        self.state.execute(
            "INSERT INTO instances (device, scratch) VALUES (?1, ?2)
             ON CONFLICT(device) DO UPDATE SET scratch = excluded.scratch",
            params![device, serde_json::to_string(scratch)?],
        )?;
        Ok(())
    }

    pub fn load_scratch(&self) -> Result<BTreeMap<DeviceId, BTreeMap<String, Value>>> {
        let mut stmt = self
            .state
            .prepare("SELECT device, scratch FROM instances")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, u32>(0)?, r.get::<_, String>(1)?)))?;
        let mut out = BTreeMap::new();
        for row in rows {
            let (device, doc) = row?;
            out.insert(device, serde_json::from_str(&doc).unwrap_or_default());
        }
        Ok(out)
    }

    // -- history --------------------------------------------------------------------------

    /// Append what the runtime journalled: state changes, rule firings, and the events that
    /// leave no state behind.
    ///
    /// The third of those is the exception that proves the rule for the first two. Most
    /// notifications repeat and say nothing a state row does not — a `level_changed` arriving
    /// four times while somebody drags a slider is one fact, and the value is the fact. But a
    /// button press is not recoverable from anything: there is no "was pressed" to read back an
    /// hour later, so if it is not written down when it happens it never existed. The runtime
    /// decides which is which from the contract, in [`crate::runtime::Runtime::emit`].
    pub fn record(&self, entries: &[Journalled]) -> Result<usize> {
        self.record_at(unix_now(), entries)
    }

    /// Append at a given time.
    ///
    /// The clock is a parameter because the miner's tests have to lay down three weeks of
    /// plausible evenings, and there is no version of that which waits three weeks.
    pub fn record_at(&self, at: i64, entries: &[Journalled]) -> Result<usize> {
        let mut written = 0;
        // One transaction: a hundred state changes from one room command is one fsync, not a
        // hundred. On a fanless box with an SD card that is the difference between keeping up
        // and falling behind.
        self.history.execute_batch("BEGIN IMMEDIATE")?;
        let result = (|| -> Result<()> {
            for entry in entries {
                match entry {
                    Journalled::State {
                        binding,
                        key,
                        value,
                        cause,
                        by,
                    } => {
                        self.history.execute(
                            "INSERT INTO events
                                (at, binding, kind, key, value, cause, actor, person, origin)
                             VALUES (?1, ?2, 'state', ?3, ?4, ?5, ?6, ?7, ?8)",
                            params![
                                at,
                                binding,
                                key,
                                value.to_string(),
                                cause.tag(),
                                cause.actor(),
                                by.person,
                                by.origin
                            ],
                        )?;
                        written += 1;
                    }
                    Journalled::Fired { automation, name } => {
                        self.history.execute(
                            "INSERT INTO events (at, binding, kind, key, value, cause, actor)
                             VALUES (?1, NULL, 'fired', NULL, ?2, 'automation', ?3)",
                            params![at, name, automation],
                        )?;
                        self.history.execute(
                            "INSERT INTO automation_audit
                                (at, phase, source, automation, suggestion, name, outcome, detail)
                             VALUES (?1, 'ran', 'runtime', ?2, NULL, ?3, 'ok', '{}')",
                            params![at, automation, name],
                        )?;
                        written += 1;
                    }
                    Journalled::Failed {
                        automation,
                        name,
                        problems,
                    } => {
                        self.history.execute(
                            "INSERT INTO automation_audit
                                (at, phase, source, automation, suggestion, name, outcome, detail)
                             VALUES (?1, 'failed', 'runtime', ?2, NULL, ?3, 'error', ?4)",
                            params![
                                at,
                                automation,
                                name,
                                serde_json::to_string(&serde_json::json!({
                                    "problems": problems,
                                }))?
                            ],
                        )?;
                        written += 1;
                    }
                    Journalled::Notification {
                        binding,
                        name,
                        args,
                        cause,
                        by,
                    } => {
                        // The event's name goes in `key`, which is what `events_lookup` indexes
                        // alongside the binding — so "how often is that button held" is the same
                        // shape of query as "how often is that light on", and costs the same.
                        //
                        // Arguments are written only when there are any. Most of these carry
                        // none at all: `clicked` and `held` are the whole message. Writing `{}`
                        // for them would put an empty JSON object into an indexed column a few
                        // hundred thousand times a year to say nothing.
                        let payload = (!args.is_empty())
                            .then(|| serde_json::to_string(args).unwrap_or_default());
                        self.history.execute(
                            "INSERT INTO events
                                (at, binding, kind, key, value, cause, actor, person, origin)
                             VALUES (?1, ?2, 'event', ?3, ?4, ?5, ?6, ?7, ?8)",
                            params![
                                at,
                                binding,
                                name,
                                payload,
                                cause.tag(),
                                cause.actor(),
                                by.person,
                                by.origin
                            ],
                        )?;
                        written += 1;
                    }
                    Journalled::RoomState {
                        room,
                        key,
                        value,
                        cause,
                        by,
                    } => {
                        // `binding` stays NULL and `room` carries it — the same row shape, so a
                        // feed over the house is one query rather than a merge.
                        self.history.execute(
                            "INSERT INTO events
                                (at, binding, room, kind, key, value, cause, actor, person, origin)
                             VALUES (?1, NULL, ?2, 'room', ?3, ?4, ?5, ?6, ?7, ?8)",
                            params![
                                at,
                                room,
                                key,
                                value.to_string(),
                                cause.tag(),
                                cause.actor(),
                                by.person,
                                by.origin
                            ],
                        )?;
                        written += 1;
                    }
                }
            }
            Ok(())
        })();
        match result {
            Ok(()) => self.history.execute_batch("COMMIT")?,
            Err(e) => {
                let _ = self.history.execute_batch("ROLLBACK");
                return Err(e);
            }
        }
        Ok(written)
    }

    pub fn event_count(&self) -> Result<i64> {
        Ok(self
            .history
            .query_row("SELECT COUNT(*) FROM events", [], |r| r.get(0))?)
    }

    /// Recent changes for one binding, newest first.
    ///
    /// State only. Events live in the same table and are asked for separately by
    /// [`Self::recent_events`] — a caller wanting "what is the history of this value" would
    /// otherwise get `clicked` rows with a null value interleaved into it.
    pub fn recent(&self, binding: BindingId, limit: usize) -> Result<Vec<(i64, String, Value)>> {
        let mut stmt = self.history.prepare(
            "SELECT at, key, value FROM events WHERE binding = ?1 AND kind = 'state' \
             ORDER BY at DESC, id DESC LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![binding, limit as i64], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?;
        Ok(rows
            .filter_map(std::result::Result::ok)
            .map(|(at, key, v)| (at, key, serde_json::from_str(&v).unwrap_or(Value::Null)))
            .collect())
    }

    /// The whole house's history, newest first — rooms and bindings in one feed.
    ///
    /// One query rather than a merge, which is the reason a room's rows live in `events` beside
    /// everything else. `binding` and `room` are each null on the rows that are not about one, so
    /// a reader can tell what a row is about without a second lookup.
    pub fn house_history(&self, limit: usize) -> Result<Vec<HistoryRow>> {
        let mut stmt = self.history.prepare(
            "SELECT at, binding, room, kind, key, value, cause, actor, person, origin FROM events \
             ORDER BY at DESC, id DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit as i64], |r| {
            Ok(HistoryRow {
                at: r.get(0)?,
                binding: r.get(1)?,
                room: r.get(2)?,
                kind: r.get(3)?,
                key: r.get(4)?,
                value: r
                    .get::<_, Option<String>>(5)?
                    .and_then(|v| serde_json::from_str(&v).ok()),
                cause: r.get(6)?,
                actor: r.get(7)?,
                person: r.get(8)?,
                origin: r.get(9)?,
            })
        })?;
        Ok(rows.filter_map(std::result::Result::ok).collect())
    }

    /// How often a binding reached a value, over a window of days.
    ///
    /// The point of returning a *number* rather than rows: history must never enter the
    /// model's context raw. Aggregate in SQL, hand the assistant one line.
    pub fn times_reached(
        &self,
        binding: BindingId,
        key: &str,
        value: &Value,
        days: i64,
    ) -> Result<i64> {
        let since = unix_now() - days * 86_400;
        Ok(self.history.query_row(
            "SELECT COUNT(*) FROM events
             WHERE binding = ?1 AND key = ?2 AND value = ?3 AND at >= ?4 AND kind = 'state'",
            params![binding, key, value.to_string(), since],
            |r| r.get(0),
        )?)
    }

    /// What a binding *did*, newest first — presses, holds, jams, scene recalls.
    ///
    /// The counterpart to [`Self::recent`], and separate from it because the two answer
    /// different questions. "What has this light been doing" wants values over time; "what has
    /// this keypad been doing" has no values at all, only a list of things that happened.
    pub fn recent_events(
        &self,
        binding: BindingId,
        limit: usize,
    ) -> Result<Vec<(i64, String, Value)>> {
        let mut stmt = self.history.prepare(
            "SELECT at, key, value FROM events WHERE binding = ?1 AND kind = 'event' \
             ORDER BY at DESC, id DESC LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![binding, limit as i64], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?,
            ))
        })?;
        Ok(rows
            .filter_map(std::result::Result::ok)
            .map(|(at, name, v)| {
                let args = v
                    .and_then(|s| serde_json::from_str(&s).ok())
                    .unwrap_or(Value::Null);
                (at, name, args)
            })
            .collect())
    }

    /// How often a binding sent an event, over a window of days.
    ///
    /// Aggregate for the same reason as [`Self::times_reached`]: this is what answers "is that
    /// keypad button actually used, or has nobody touched it since it was installed".
    pub fn times_sent(&self, binding: BindingId, name: &str, days: i64) -> Result<i64> {
        let since = unix_now() - days * 86_400;
        Ok(self.history.query_row(
            "SELECT COUNT(*) FROM events
             WHERE binding = ?1 AND key = ?2 AND at >= ?3 AND kind = 'event'",
            params![binding, name, since],
            |r| r.get(0),
        )?)
    }

    /// Drop events older than `days`. History is large by design; it should not be unbounded.
    ///
    /// Note an event written this second is not "older than 0 days" — use
    /// [`Self::prune_before`] when you mean *everything*.
    pub fn prune(&self, days: i64) -> Result<usize> {
        self.prune_before(unix_now() - days * 86_400)
    }

    /// Drop everything recorded before a unix timestamp. The primitive [`Self::prune`] is
    /// built on, and what a "clear history before this date" control calls.
    pub fn prune_before(&self, cutoff: i64) -> Result<usize> {
        Ok(self
            .history
            .execute("DELETE FROM events WHERE at < ?1", params![cutoff])?)
    }

    // -- what was asked for ----------------------------------------------------------------

    /// Record a request, whether or not it worked.
    ///
    /// Called for every tool call a person's turn makes. The refusals matter most: eleven attempts
    /// at a light that does not exist is somebody telling the house exactly what they want it to
    /// have, and it is invisible in an effects-only history.
    pub fn record_intent(&self, intent: &Intent) -> Result<()> {
        self.record_intent_at(unix_now(), intent)
    }

    pub fn record_intent_at(&self, at: i64, intent: &Intent) -> Result<()> {
        self.history.execute(
            "INSERT INTO intents
                (at, surface, room, said, tool, target, outcome, detail, person, origin)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                at,
                intent.surface,
                intent.room,
                intent.said,
                intent.tool,
                intent.target,
                intent.outcome,
                intent.detail,
                // NULL, not `''`, so "nobody said" is one value to query for. Same rule as the
                // two columns on `events` beside it.
                Some(intent.person.as_str()).filter(|p| !p.is_empty()),
                Some(intent.origin.as_str()).filter(|o| !o.is_empty()),
            ],
        )?;
        Ok(())
    }

    /// Requests that were refused, grouped by what was asked for, most-asked first.
    ///
    /// The shape a reviewer or a proposer wants: not the eleven individual failures, but "eleven
    /// attempts at `porch light`, always `nothing here matches`". Aggregate on the way out, like
    /// everything else that leaves this file for a model.
    pub fn unmet_requests(&self, since: i64, limit: usize) -> Result<Vec<UnmetRequest>> {
        let mut stmt = self.history.prepare(
            "SELECT target, outcome, COUNT(*) AS times, MAX(at) AS last_at,
                    COUNT(DISTINCT said) AS phrasings, MIN(said) AS example
             FROM intents
             WHERE at >= ?1 AND outcome <> 'ok' AND target IS NOT NULL AND target <> ''
             GROUP BY target, outcome
             ORDER BY times DESC
             LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![since, limit as i64], |r| {
            Ok(UnmetRequest {
                target: r.get(0)?,
                outcome: r.get(1)?,
                times: r.get(2)?,
                last_at: r.get(3)?,
                phrasings: r.get(4)?,
                example: r.get::<_, Option<String>>(5)?.unwrap_or_default(),
            })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// How many requests arrived, and how many were refused, over a window.
    ///
    /// One line for a digest: "412 requests this month, 23 of them refused" tells a reviewer
    /// whether the house is working for the people in it.
    pub fn intent_summary(&self, since: i64) -> Result<(i64, i64)> {
        Ok(self.history.query_row(
            "SELECT COUNT(*), SUM(CASE WHEN outcome <> 'ok' THEN 1 ELSE 0 END)
             FROM intents WHERE at >= ?1",
            params![since],
            |r| Ok((r.get(0)?, r.get::<_, Option<i64>>(1)?.unwrap_or(0))),
        )?)
    }

    /// Drop intents older than a cutoff. Same window as the event stream.
    pub fn prune_intents_before(&self, cutoff: i64) -> Result<usize> {
        Ok(self
            .history
            .execute("DELETE FROM intents WHERE at < ?1", params![cutoff])?)
    }

    // -- automation decision trail --------------------------------------------------------

    /// Append one automation lifecycle record. Failure to write this is reported to the caller
    /// but never turns a successful lighting command into a failed one; callers that are on the
    /// interactive path log the failure and preserve the house action.
    pub fn record_automation_audit(
        &self,
        phase: &str,
        source: &str,
        automation: Option<AutomationId>,
        suggestion: Option<i64>,
        name: &str,
        outcome: &str,
        detail: &Value,
    ) -> Result<()> {
        self.history.execute(
            "INSERT INTO automation_audit
                (at, phase, source, automation, suggestion, name, outcome, detail)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                unix_now(),
                phase,
                source,
                automation,
                suggestion,
                name,
                outcome,
                serde_json::to_string(detail)?,
            ],
        )?;
        Ok(())
    }

    /// Most recent automation decisions first. The UI deliberately asks for a small window: it
    /// is a decision trail, not an event firehose.
    pub fn automation_audit(&self, limit: usize) -> Result<Vec<AutomationAudit>> {
        let mut stmt = self.history.prepare(
            "SELECT id, at, phase, source, automation, suggestion, name, outcome, detail
             FROM automation_audit ORDER BY at DESC, id DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit.clamp(1, 500) as i64], |r| {
            let detail: String = r.get(8)?;
            Ok(AutomationAudit {
                id: r.get(0)?,
                at: r.get(1)?,
                phase: r.get(2)?,
                source: r.get(3)?,
                automation: r.get(4)?,
                suggestion: r.get(5)?,
                name: r.get(6)?,
                outcome: r.get(7)?,
                detail: serde_json::from_str(&detail).unwrap_or(Value::Null),
            })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Same retention policy as raw events and intents: this record includes names and reasons,
    /// so keeping it longer than the house timeline would be both misleading and too invasive.
    pub fn prune_automation_audit_before(&self, cutoff: i64) -> Result<usize> {
        Ok(self.history.execute(
            "DELETE FROM automation_audit WHERE at < ?1",
            params![cutoff],
        )?)
    }

    // -- what the house has been told about itself -------------------------------------------

    /// Write a proposed note. Returns its id, or `None` if this target already has that thought.
    ///
    /// The duplicate case is not an error. An assistant that works out the same true thing twice
    /// has not done anything wrong — it just has nothing new to say, and the caller should treat
    /// that as "already known" rather than as a failure to report.
    pub fn record_note(&self, note: &Note) -> Result<Option<i64>> {
        let changed = self.config.execute(
            "INSERT OR IGNORE INTO notes
                (at, room, note, because, source, review, review_notes, reviewed_at, fingerprint)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                note.at,
                note.room,
                note.note,
                note.because,
                note.source,
                note.review,
                note.review_notes,
                note.reviewed_at,
                note.fingerprint,
            ],
        )?;
        if changed == 0 {
            return Ok(None);
        }
        Ok(Some(self.config.last_insert_rowid()))
    }

    /// Every note, newest first. `review` filters to one verdict when given.
    pub fn notes(&self, review: Option<&str>) -> Result<Vec<Note>> {
        let mut stmt = self.config.prepare(
            "SELECT id, at, room, note, because, source, review, review_notes, reviewed_at,
                    fingerprint
             FROM notes
             WHERE ?1 IS NULL OR review = ?1
             ORDER BY at DESC, id DESC",
        )?;
        let rows = stmt.query_map(params![review], |r| {
            Ok(Note {
                id: r.get(0)?,
                at: r.get(1)?,
                room: r.get(2)?,
                note: r.get(3)?,
                because: r.get(4)?,
                source: r.get(5)?,
                review: r.get(6)?,
                review_notes: r.get(7)?,
                reviewed_at: r.get(8)?,
                fingerprint: r.get(9)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Record what a review decided about one note.
    pub fn set_note_review(&self, id: i64, review: &str, notes: &str, at: i64) -> Result<bool> {
        let changed = self.config.execute(
            "UPDATE notes SET review = ?2, review_notes = ?3, reviewed_at = ?4 WHERE id = ?1",
            params![id, review, notes, at],
        )?;
        Ok(changed > 0)
    }

    /// Forget a note entirely.
    ///
    /// Deleted rather than marked, unlike a dismissed suggestion. A suggestion's dismissal has to
    /// be remembered so the household is not asked twice; a note that turned out to be wrong is
    /// just wrong, and keeping the row would only stop a later, better-founded version of the same
    /// thought from being proposed.
    pub fn forget_note(&self, id: i64) -> Result<bool> {
        Ok(self
            .config
            .execute("DELETE FROM notes WHERE id = ?1", params![id])?
            > 0)
    }

    // -- what the miner asks ---------------------------------------------------------------
    //
    // Every query here reduces in SQL and returns something small. The detectors in
    // [`crate::house::insight`] compose these and do the scoring; none of them ever sees a row
    // it did not aggregate, which is the same rule that keeps history out of model context.
    //
    // `cause <> 'automation'` appears in all of them and is the load-bearing part: a rule's own
    // output is not evidence for writing that rule. `IS NOT NULL` goes with it because a row
    // written before schema 2 has no attribution, and an unattributed change is one the miner
    // must not read as a person's doing.

    /// When a binding reached a value, over a window, excluding anything a rule did.
    pub fn reached(
        &self,
        binding: BindingId,
        key: &str,
        value: &Value,
        since: i64,
    ) -> Result<Vec<i64>> {
        let mut stmt = self.history.prepare(
            "SELECT at FROM events
             WHERE binding = ?1 AND key = ?2 AND value = ?3 AND at >= ?4
               AND kind = 'state' AND cause IS NOT NULL AND cause <> 'automation'
             ORDER BY at",
        )?;
        let rows = stmt.query_map(params![binding, key, value.to_string(), since], |r| {
            r.get(0)
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// The same, but only what a *person* did. A habit is something somebody chose; a sensor
    /// tripping is the occasion for it, not the habit itself.
    pub fn reached_by_person(
        &self,
        binding: BindingId,
        key: &str,
        value: &Value,
        since: i64,
    ) -> Result<Vec<i64>> {
        let mut stmt = self.history.prepare(&format!(
            "SELECT at FROM events
                 WHERE binding = ?1 AND key = ?2 AND value = ?3 AND at >= ?4
                   AND kind = 'state' AND cause IN {PERSON_CAUSES}
                 ORDER BY at"
        ))?;
        let rows = stmt.query_map(params![binding, key, value.to_string(), since], |r| {
            r.get(0)
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// How many times a rule fired, and how many of those a person undid within `grace`
    /// seconds by putting the same binding back the other way.
    ///
    /// The cheapest quality signal in the system: a rule whose every firing is immediately
    /// reversed is a rule nobody wanted, and this is a query rather than a hunch.
    pub fn undo_rate(&self, automation: AutomationId, grace: i64) -> Result<(i64, i64)> {
        let fired: i64 = self.history.query_row(
            "SELECT COUNT(*) FROM events WHERE kind = 'fired' AND actor = ?1",
            params![automation],
            |r| r.get(0),
        )?;
        let undone: i64 = self.history.query_row(
            &format!(
                "SELECT COUNT(*) FROM events a
             WHERE a.kind = 'state' AND a.cause = 'automation' AND a.actor = ?1
               AND EXISTS (
                 SELECT 1 FROM events p
                 WHERE p.binding = a.binding AND p.key = a.key AND p.kind = 'state'
                   AND p.cause IN {PERSON_CAUSES} AND p.value <> a.value
                   AND p.at > a.at AND p.at <= a.at + ?2)"
            ),
            params![automation, grace],
            |r| r.get(0),
        )?;
        Ok((fired, undone))
    }

    // -- what the assistant may ask -------------------------------------------------------
    //
    // Still aggregates, never rows — history must not enter model context raw, and that rule is
    // not up for renegotiation. What *was* wrong was the vocabulary: one `times_reached` count
    // cannot answer "when did the kids get home?", "how long did the heating run last week?", or
    // "does this ever happen when the telly is on?". Those are all aggregates too. A model that
    // can only count cannot reason about a house; a model given last-time, per-day, duration and
    // co-occurrence can, and the privacy shape is identical.

    /// When a binding last reached a value. `None` if it never did in the window.
    ///
    /// Answers "when did somebody last get home", "when did I last leave the garage open".
    pub fn last_reached(
        &self,
        binding: BindingId,
        key: &str,
        value: &Value,
        since: i64,
    ) -> Result<Option<i64>> {
        Ok(self
            .history
            .query_row(
                "SELECT MAX(at) FROM events
                 WHERE binding = ?1 AND key = ?2 AND value = ?3 AND at >= ?4 AND kind = 'state'",
                params![binding, key, value.to_string(), since],
                |r| r.get::<_, Option<i64>>(0),
            )
            .optional()?
            .flatten())
    }

    /// How many times a binding reached a value, per local day, newest day first.
    ///
    /// `(day, count)` where `day` is a count of local days since the epoch — grouped in Rust
    /// rather than SQL because "which local day" is a calendar question and a DST day is 23 or 25
    /// hours long, which `at / 86400` gets wrong.
    pub fn per_day(
        &self,
        binding: BindingId,
        key: &str,
        value: &Value,
        since: i64,
    ) -> Result<Vec<(i64, i64)>> {
        let times = self.reached_any(binding, key, value, since)?;
        let mut counts: BTreeMap<i64, i64> = BTreeMap::new();
        for at in times {
            *counts
                .entry(crate::house::clock::local_day(at))
                .or_insert(0) += 1;
        }
        let mut out: Vec<(i64, i64)> = counts.into_iter().collect();
        out.reverse();
        Ok(out)
    }

    /// How long a binding spent at a value, in seconds, over a window.
    ///
    /// Answers "how long was the heating on last week", "how long is the garage usually open".
    /// A span still open at the end of the window is counted up to the window's end, which is the
    /// honest reading of "so far".
    pub fn time_at_value(
        &self,
        binding: BindingId,
        key: &str,
        value: &Value,
        since: i64,
        until: i64,
    ) -> Result<i64> {
        let mut stmt = self.history.prepare(
            "SELECT at, value FROM events
             WHERE binding = ?1 AND key = ?2 AND at >= ?3 AND at <= ?4 AND kind = 'state'
             ORDER BY at",
        )?;
        let rows = stmt.query_map(params![binding, key, since, until], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
        })?;

        let wanted = value.to_string();
        let mut total = 0;
        let mut entered: Option<i64> = None;
        for row in rows {
            let (at, seen) = row?;
            match (&entered, seen == wanted) {
                (None, true) => entered = Some(at),
                (Some(start), false) => {
                    total += at - start;
                    entered = None;
                }
                _ => {}
            }
        }
        // Still there when the window closed.
        if let Some(start) = entered {
            total += until - start;
        }
        Ok(total)
    }

    /// How often one binding reaching a value is accompanied by another already at a value.
    ///
    /// `(times, of)` — "the lamp went off 14 times, and on 12 of those the television was on".
    /// The question behind "does this ever happen while I'm watching something", which is what
    /// makes the difference between a routine somebody wants and one that interrupts them.
    pub fn co_occurrence(
        &self,
        binding: BindingId,
        key: &str,
        value: &Value,
        other: BindingId,
        other_key: &str,
        other_value: &Value,
        window: i64,
        since: i64,
    ) -> Result<(i64, i64)> {
        let occasions = self.reached_any(binding, key, value, since)?;
        let mut together = 0;
        for at in &occasions {
            // The other binding's most recent value at that moment — its *state*, not a
            // coincident change, which is the difference between "while the TV was on" and "at
            // the same instant the TV came on".
            let matched: Option<String> = self
                .history
                .query_row(
                    "SELECT value FROM events
                     WHERE binding = ?1 AND key = ?2 AND at <= ?3 AND at >= ?4 AND kind = 'state'
                     ORDER BY at DESC LIMIT 1",
                    params![other, other_key, at, at - window],
                    |r| r.get(0),
                )
                .optional()?;
            if matched.as_deref() == Some(other_value.to_string().as_str()) {
                together += 1;
            }
        }
        Ok((together, occasions.len() as i64))
    }

    /// Every time a binding reached a value, whoever or whatever caused it.
    ///
    /// The unfiltered sibling of [`Self::reached`]. For questions *about the house* — "how often
    /// does the hall light come on" — where a rule's doing counts as much as a person's. Never
    /// used as mining evidence, which is what `reached` and `reached_by_person` are for.
    pub fn reached_any(
        &self,
        binding: BindingId,
        key: &str,
        value: &Value,
        since: i64,
    ) -> Result<Vec<i64>> {
        let mut stmt = self.history.prepare(
            "SELECT at FROM events
             WHERE binding = ?1 AND key = ?2 AND value = ?3 AND at >= ?4 AND kind = 'state'
             ORDER BY at",
        )?;
        let rows = stmt.query_map(params![binding, key, value.to_string(), since], |r| {
            r.get(0)
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Every recorded change to one key, with the value it changed to.
    ///
    /// What the backtester replays. Ordered, because the `state_for` semantics depend on what
    /// happened next — a wait cancelled by the value coming back is a firing that never was.
    pub fn changes(&self, binding: BindingId, key: &str, since: i64) -> Result<Vec<(i64, Value)>> {
        let mut stmt = self.history.prepare(
            "SELECT at, value FROM events
             WHERE binding = ?1 AND key = ?2 AND at >= ?3 AND kind = 'state'
             ORDER BY at",
        )?;
        let rows = stmt.query_map(params![binding, key, since], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
        })?;
        Ok(rows
            .filter_map(std::result::Result::ok)
            .map(|(at, v)| (at, serde_json::from_str(&v).unwrap_or(Value::Null)))
            .collect())
    }

    /// What a key's value was at an instant — the most recent change at or before it.
    ///
    /// `None` when the house had never reported that key yet, which a caller must not read as
    /// `false`: "never said" and "said no" are different, and conflating them would let a
    /// backtest credit a condition that nothing ever satisfied.
    pub fn value_at(
        &self,
        binding: BindingId,
        key: &str,
        at: i64,
        since: i64,
    ) -> Result<Option<Value>> {
        let raw: Option<String> = self
            .history
            .query_row(
                "SELECT value FROM events
                 WHERE binding = ?1 AND key = ?2 AND at <= ?3 AND at >= ?4 AND kind = 'state'
                 ORDER BY at DESC LIMIT 1",
                params![binding, key, at, since],
                |r| r.get(0),
            )
            .optional()?;
        Ok(raw.map(|v| serde_json::from_str(&v).unwrap_or(Value::Null)))
    }

    /// When a rule's firings were undone by hand, so a proposer can see the *shape* of the
    /// disagreement rather than just its count.
    ///
    /// "Undone eleven times" says a rule is wrong. "Undone eleven times, always at a weekend" says
    /// what the amendment is.
    pub fn undo_moments(
        &self,
        automation: AutomationId,
        grace: i64,
        since: i64,
    ) -> Result<Vec<i64>> {
        let mut stmt = self.history.prepare(&format!(
            "SELECT a.at FROM events a
             WHERE a.kind = 'state' AND a.cause = 'automation' AND a.actor = ?1 AND a.at >= ?3
               AND EXISTS (
                 SELECT 1 FROM events p
                 WHERE p.binding = a.binding AND p.key = a.key AND p.kind = 'state'
                   AND p.cause IN {PERSON_CAUSES} AND p.value <> a.value
                   AND p.at > a.at AND p.at <= a.at + ?2)
             ORDER BY a.at"
        ))?;
        let rows = stmt.query_map(params![automation, grace, since], |r| r.get(0))?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Total rows, and the oldest timestamp — so the UI can say "watching for three days" and
    /// mean it, rather than showing an empty list that looks broken.
    pub fn history_span(&self) -> Result<(i64, Option<i64>)> {
        Ok(self
            .history
            .query_row("SELECT COUNT(*), MIN(at) FROM events", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })?)
    }

    // -- suggestions -----------------------------------------------------------------------

    /// Store a mined suggestion, keeping whatever the household already decided about it.
    ///
    /// `ON CONFLICT … DO UPDATE` on the fingerprint rather than an insert: re-mining the same
    /// pattern must refresh its evidence without resurrecting something that was dismissed.
    /// That single clause is what stops this feature from being an annoyance.
    pub fn save_suggestion(&self, fingerprint: &str, doc: &str, status: &str) -> Result<i64> {
        Ok(self.config.query_row(
            "INSERT INTO suggestions (fingerprint, doc, status, until) VALUES (?1, ?2, ?3, 0)
             ON CONFLICT(fingerprint) DO UPDATE SET doc = excluded.doc
             RETURNING id",
            params![fingerprint, doc, status],
            |r| r.get(0),
        )?)
    }

    /// Every suggestion, with its id and what was decided about it.
    pub fn suggestions(&self) -> Result<Vec<StoredSuggestion>> {
        let mut stmt = self.config.prepare(
            "SELECT id, fingerprint, doc, status, until, review, review_notes, reviewed_at
             FROM suggestions ORDER BY id",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(StoredSuggestion {
                id: r.get(0)?,
                fingerprint: r.get(1)?,
                doc: r.get(2)?,
                status: r.get(3)?,
                until: r.get(4)?,
                review: r.get(5)?,
                review_notes: r.get(6)?,
                reviewed_at: r.get(7)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Record a reviewer's verdict, and the possibly-amended document with it.
    ///
    /// One statement rather than two, because a stored amendment whose verdict did not land — or
    /// the reverse — is a routine that says one thing and does another.
    pub fn set_suggestion_review(
        &self,
        id: i64,
        doc: &str,
        review: &str,
        notes: &str,
    ) -> Result<bool> {
        let n = self.config.execute(
            "UPDATE suggestions SET doc = ?2, review = ?3, review_notes = ?4, reviewed_at = ?5
             WHERE id = ?1",
            params![id, doc, review, notes, unix_now()],
        )?;
        Ok(n > 0)
    }

    pub fn set_suggestion_status(&self, id: i64, status: &str, until: i64) -> Result<bool> {
        let n = self.config.execute(
            "UPDATE suggestions SET status = ?2, until = ?3 WHERE id = ?1",
            params![id, status, until],
        )?;
        Ok(n > 0)
    }

    /// Forget a suggestion entirely. Used when the devices it names have gone away — keeping a
    /// dismissal for a rule that can no longer be written is just a row nobody can act on.
    pub fn forget_suggestion(&self, id: i64) -> Result<()> {
        self.config
            .execute("DELETE FROM suggestions WHERE id = ?1", params![id])?;
        Ok(())
    }

    // -- who lives here, and what has been paired ----------------------------------------

    pub fn people(&self) -> Result<Vec<Person>> {
        let mut stmt = self.config.prepare(
            "SELECT id, name, email, role, created, remote, remote_at FROM people ORDER BY id",
        )?;
        let rows = stmt.query_map([], person_row)?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    pub fn person(&self, id: i64) -> Result<Option<Person>> {
        Ok(self
            .config
            .query_row(
                "SELECT id, name, email, role, created, remote, remote_at FROM people WHERE id = ?1",
                params![id],
                person_row,
            )
            .optional()?)
    }

    /// Look somebody up by the address they sign in with.
    ///
    /// Lower-cased on the way in and on the way out. Addresses are compared case-insensitively
    /// by every mail system on earth, and a household where `Sam@` and `sam@` are two people is
    /// a household where one of them cannot get in and nobody can see why.
    pub fn person_by_email(&self, email: &str) -> Result<Option<Person>> {
        Ok(self
            .config
            .query_row(
                "SELECT id, name, email, role, created, remote, remote_at
                 FROM people WHERE email = ?1",
                params![email.trim().to_lowercase()],
                person_row,
            )
            .optional()?)
    }

    pub fn add_person(&self, name: &str, email: &str, role: &str) -> Result<i64> {
        self.config.execute(
            "INSERT INTO people (name, email, role, created) VALUES (?1, ?2, ?3, ?4)",
            params![name, email.trim().to_lowercase(), role, unix_now()],
        )?;
        Ok(self.config.last_insert_rowid())
    }

    pub fn update_person(&self, id: i64, name: &str, email: &str, role: &str) -> Result<bool> {
        let n = self.config.execute(
            "UPDATE people SET name = ?2, email = ?3, role = ?4 WHERE id = ?1",
            params![id, name, email.trim().to_lowercase(), role],
        )?;
        Ok(n > 0)
    }

    /// Grant or take away this person's remote access. `state` is `active` or `revoked`.
    ///
    /// Revoking is a write here and nowhere else, which is what makes it work with the uplink
    /// down: the cloud can say who a person is, but only the controller says whether they may
    /// come in.
    pub fn set_person_remote(&self, id: i64, state: &str) -> Result<bool> {
        let n = self.config.execute(
            "UPDATE people SET remote = ?2, remote_at = ?3 WHERE id = ?1",
            params![id, state, unix_now()],
        )?;
        Ok(n > 0)
    }

    /// Remove somebody, and every device paired as them.
    ///
    /// The peers go too. A phone left pinned to a person who no longer lives here still
    /// authenticates — the row that made it *theirs* is what was deleted, not the key.
    pub fn remove_person(&self, id: i64) -> Result<bool> {
        self.config
            .execute("DELETE FROM peers WHERE person = ?1", params![id])?;
        // Do not depend on SQLite's connection-local foreign-key pragma for a security
        // credential. A person who has been removed must not leave an active code behind.
        self.config.execute(
            "DELETE FROM access_code_assignments
             WHERE code IN (SELECT id FROM access_codes WHERE person = ?1)",
            params![id],
        )?;
        self.config
            .execute("DELETE FROM access_codes WHERE person = ?1", params![id])?;
        let n = self
            .config
            .execute("DELETE FROM people WHERE id = ?1", params![id])?;
        Ok(n > 0)
    }

    // -- identity-owned access credentials ----------------------------------------------

    pub fn access_codes(&self) -> Result<Vec<AccessCode>> {
        let mut stmt = self.config.prepare(
            "SELECT id, person, label, kind, digits, valid_from, valid_until, rotation_days,
                    rotate_at, created, updated
             FROM access_codes ORDER BY person, created, id",
        )?;
        let rows = stmt.query_map([], access_code_row)?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    pub fn access_code(&self, id: i64) -> Result<Option<AccessCode>> {
        Ok(self
            .config
            .query_row(
                "SELECT id, person, label, kind, digits, valid_from, valid_until, rotation_days,
                        rotate_at, created, updated
                 FROM access_codes WHERE id = ?1",
                params![id],
                access_code_row,
            )
            .optional()?)
    }

    pub fn access_code_material(&self, id: i64) -> Result<Option<AccessCodeMaterial>> {
        Ok(self
            .config
            .query_row(
                "SELECT id, person, label, kind, digits, valid_from, valid_until, rotation_days,
                        rotate_at, created, updated, code
                 FROM access_codes WHERE id = ?1",
                params![id],
                |row| {
                    Ok(AccessCodeMaterial {
                        access: access_code_row(row)?,
                        code: row.get(11)?,
                    })
                },
            )
            .optional()?)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn add_access_code(
        &self,
        person: i64,
        label: &str,
        code: &str,
        kind: &str,
        valid_from: i64,
        valid_until: i64,
        rotation_days: i64,
        rotate_at: i64,
    ) -> Result<i64> {
        let now = unix_now();
        self.config.execute(
            "INSERT INTO access_codes
             (person, label, code, kind, digits, valid_from, valid_until, rotation_days,
              rotate_at, created, updated)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?10)",
            params![
                person,
                label,
                code,
                kind,
                code.len() as i64,
                valid_from,
                valid_until,
                rotation_days,
                rotate_at,
                now,
            ],
        )?;
        Ok(self.config.last_insert_rowid())
    }

    /// Replace the secret while preserving the record and every desired panel assignment.
    pub fn rotate_access_code(&self, id: i64, code: &str, rotate_at: i64) -> Result<bool> {
        let n = self.config.execute(
            "UPDATE access_codes SET code = ?2, digits = ?3, rotate_at = ?4, updated = ?5
             WHERE id = ?1",
            params![id, code, code.len() as i64, rotate_at, unix_now()],
        )?;
        if n > 0 {
            self.config.execute(
                "UPDATE access_code_assignments
                 SET desired = 1, status = 'pending', detail = '', updated = ?2
                 WHERE code = ?1 AND desired = 1",
                params![id, unix_now()],
            )?;
        }
        Ok(n > 0)
    }

    pub fn remove_access_code(&self, id: i64) -> Result<bool> {
        let assigned: i64 = self.config.query_row(
            "SELECT COUNT(*) FROM access_code_assignments WHERE code = ?1",
            params![id],
            |row| row.get(0),
        )?;
        if assigned > 0 {
            anyhow::bail!("unassign this code from every panel before removing it");
        }
        Ok(self
            .config
            .execute("DELETE FROM access_codes WHERE id = ?1", params![id])?
            > 0)
    }

    pub fn access_code_assignments(&self) -> Result<Vec<AccessCodeAssignment>> {
        let mut stmt = self.config.prepare(
            "SELECT code, panel, desired, status, detail, applied_at, updated
             FROM access_code_assignments ORDER BY code, panel",
        )?;
        let rows = stmt.query_map([], access_code_assignment_row)?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    pub fn access_code_assignments_for(&self, code: i64) -> Result<Vec<AccessCodeAssignment>> {
        let mut stmt = self.config.prepare(
            "SELECT code, panel, desired, status, detail, applied_at, updated
             FROM access_code_assignments WHERE code = ?1 ORDER BY panel",
        )?;
        let rows = stmt.query_map(params![code], access_code_assignment_row)?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    pub fn desire_access_code(&self, code: i64, panel: u32, desired: bool) -> Result<()> {
        self.config.execute(
            "INSERT INTO access_code_assignments
             (code, panel, desired, status, detail, applied_at, updated)
             VALUES (?1, ?2, ?3, 'pending', '', 0, ?4)
             ON CONFLICT(code, panel) DO UPDATE SET
                 desired = excluded.desired, status = 'pending', detail = '', updated = excluded.updated",
            params![code, panel, desired, unix_now()],
        )?;
        Ok(())
    }

    pub fn set_access_code_assignment_status(
        &self,
        code: i64,
        panel: u32,
        status: &str,
        detail: &str,
        applied: bool,
    ) -> Result<bool> {
        let n = self.config.execute(
            "UPDATE access_code_assignments
             SET status = ?3, detail = ?4, applied_at = CASE WHEN ?5 THEN ?6 ELSE applied_at END,
                 updated = ?6
             WHERE code = ?1 AND panel = ?2",
            params![code, panel, status, detail, applied, unix_now()],
        )?;
        Ok(n > 0)
    }

    pub fn forget_access_code_assignment(&self, code: i64, panel: u32) -> Result<bool> {
        Ok(self.config.execute(
            "DELETE FROM access_code_assignments WHERE code = ?1 AND panel = ?2",
            params![code, panel],
        )? > 0)
    }

    pub fn peers(&self) -> Result<Vec<Peer>> {
        let mut stmt = self.config.prepare(
            "SELECT fingerprint, pubkey, label, person, paired, last_seen
             FROM peers ORDER BY paired DESC",
        )?;
        let rows = stmt.query_map([], peer_row)?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    pub fn peer(&self, fingerprint: &str) -> Result<Option<Peer>> {
        Ok(self
            .config
            .query_row(
                "SELECT fingerprint, pubkey, label, person, paired, last_seen
                 FROM peers WHERE fingerprint = ?1",
                params![fingerprint],
                peer_row,
            )
            .optional()?)
    }

    /// Pin a device's public key.
    ///
    /// `INSERT OR REPLACE` deliberately: re-pairing the same phone — after a reinstall, say —
    /// produces the same fingerprint and should reset its label and owner rather than fail.
    pub fn save_peer(
        &self,
        fingerprint: &str,
        pubkey: &str,
        label: &str,
        person: Option<i64>,
    ) -> Result<()> {
        self.config.execute(
            "INSERT INTO peers (fingerprint, pubkey, label, person, paired, last_seen)
             VALUES (?1, ?2, ?3, ?4, ?5, ?5)
             ON CONFLICT(fingerprint) DO UPDATE SET
                 pubkey = excluded.pubkey, label = excluded.label, person = excluded.person",
            params![fingerprint, pubkey, label, person, unix_now()],
        )?;
        Ok(())
    }

    pub fn touch_peer(&self, fingerprint: &str) -> Result<()> {
        self.config.execute(
            "UPDATE peers SET last_seen = ?2 WHERE fingerprint = ?1",
            params![fingerprint, unix_now()],
        )?;
        Ok(())
    }

    /// Unpair. The one revocation here that is immediate rather than an expiry — see the note
    /// on [`crate::site`].
    pub fn forget_peer(&self, fingerprint: &str) -> Result<bool> {
        let n = self.config.execute(
            "DELETE FROM peers WHERE fingerprint = ?1",
            params![fingerprint],
        )?;
        Ok(n > 0)
    }

    pub fn begin_pairing(
        &self,
        pin: &str,
        expires: i64,
        person: Option<i64>,
        label: &str,
    ) -> Result<()> {
        self.config.execute(
            "INSERT OR REPLACE INTO pairings (pin, expires, person, label) VALUES (?1, ?2, ?3, ?4)",
            params![pin, expires, person, label],
        )?;
        Ok(())
    }

    /// Consume a PIN, if it is live. Returns who it was opened for.
    ///
    /// One statement, and it deletes: a PIN that could be used twice is a PIN that pairs the
    /// attacker who was watching the screen as well as the person holding the phone. `RETURNING`
    /// makes the read and the delete the same operation, so two requests racing on the same PIN
    /// cannot both win.
    pub fn take_pairing(&self, pin: &str, now: i64) -> Result<Option<(Option<i64>, String)>> {
        Ok(self
            .config
            .query_row(
                "DELETE FROM pairings WHERE pin = ?1 AND expires > ?2
                 RETURNING person, label",
                params![pin, now],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
    }

    pub fn expire_pairings(&self, now: i64) -> Result<usize> {
        Ok(self
            .config
            .execute("DELETE FROM pairings WHERE expires <= ?1", params![now])?)
    }

    pub fn consents(&self) -> Result<Vec<Consent>> {
        let mut stmt = self.config.prepare(
            "SELECT id, dealer, scope, granted_by, at, until, revoked_at
             FROM consents ORDER BY at DESC",
        )?;
        let rows = stmt.query_map([], consent_row)?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    pub fn record_consent(
        &self,
        dealer: &str,
        scope: &str,
        granted_by: Option<i64>,
        until: i64,
    ) -> Result<i64> {
        self.config.execute(
            "INSERT INTO consents (dealer, scope, granted_by, at, until) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![dealer, scope, granted_by, unix_now(), until],
        )?;
        Ok(self.config.last_insert_rowid())
    }

    /// The live consent for a dealer, if there is one.
    ///
    /// Newest first, so re-granting after a revocation works without having to tidy up the old
    /// row — and the trail of both stays readable, which is the point of keeping them.
    pub fn consent_for(&self, dealer: &str, now: i64) -> Result<Option<Consent>> {
        Ok(self
            .config
            .query_row(
                "SELECT id, dealer, scope, granted_by, at, until, revoked_at
                 FROM consents
                 WHERE dealer = ?1 AND revoked_at = 0 AND (until = 0 OR until > ?2)
                 ORDER BY at DESC LIMIT 1",
                params![dealer, now],
                consent_row,
            )
            .optional()?)
    }

    pub fn revoke_consent(&self, id: i64) -> Result<bool> {
        let n = self.config.execute(
            "UPDATE consents SET revoked_at = ?2 WHERE id = ?1 AND revoked_at = 0",
            params![id, unix_now()],
        )?;
        Ok(n > 0)
    }
}

fn person_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Person> {
    Ok(Person {
        id: r.get(0)?,
        name: r.get(1)?,
        email: r.get(2)?,
        role: r.get(3)?,
        created: r.get(4)?,
        remote: r.get(5)?,
        remote_at: r.get(6)?,
    })
}

fn access_code_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<AccessCode> {
    Ok(AccessCode {
        id: r.get(0)?,
        person: r.get(1)?,
        label: r.get(2)?,
        kind: r.get(3)?,
        digits: r.get(4)?,
        valid_from: r.get(5)?,
        valid_until: r.get(6)?,
        rotation_days: r.get(7)?,
        rotate_at: r.get(8)?,
        created: r.get(9)?,
        updated: r.get(10)?,
    })
}

fn access_code_assignment_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<AccessCodeAssignment> {
    Ok(AccessCodeAssignment {
        code: r.get(0)?,
        panel: r.get(1)?,
        desired: r.get(2)?,
        status: r.get(3)?,
        detail: r.get(4)?,
        applied_at: r.get(5)?,
        updated: r.get(6)?,
    })
}

fn peer_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Peer> {
    Ok(Peer {
        fingerprint: r.get(0)?,
        pubkey: r.get(1)?,
        label: r.get(2)?,
        person: r.get(3)?,
        paired: r.get(4)?,
        last_seen: r.get(5)?,
    })
}

fn consent_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Consent> {
    Ok(Consent {
        id: r.get(0)?,
        dealer: r.get(1)?,
        scope: r.get(2)?,
        granted_by: r.get(3)?,
        at: r.get(4)?,
        until: r.get(5)?,
        revoked_at: r.get(6)?,
    })
}

#[cfg(test)]
mod audit_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn automation_decisions_are_append_only_and_queryable() {
        let store = Store::memory().expect("opens");
        store
            .record_automation_audit(
                "verified",
                "ui",
                Some(7),
                None,
                "Hall light after motion",
                "advisory",
                &json!({ "warnings": ["history replay: not enough history"] }),
            )
            .expect("records");
        store
            .record_automation_audit(
                "activated",
                "ui",
                Some(7),
                None,
                "Hall light after motion",
                "advisory",
                &json!({}),
            )
            .expect("records next step");

        let entries = store.automation_audit(20).expect("reads");
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].phase, "activated");
        assert_eq!(entries[1].automation, Some(7));
        assert_eq!(
            entries[1].detail["warnings"][0],
            "history replay: not enough history"
        );
    }

    #[test]
    fn saving_a_suggestion_returns_its_stable_identity() {
        let store = Store::memory().expect("opens");
        let first = store
            .save_suggestion("the-rule", "{}", "proposed")
            .expect("saves");
        let refreshed = store
            .save_suggestion("the-rule", "{\"new\":true}", "proposed")
            .expect("refreshes");
        assert_eq!(first, refreshed);
    }

    #[test]
    fn a_fired_rule_action_error_reaches_the_audit_trail() {
        let store = Store::memory().expect("opens");
        store
            .record_at(
                123,
                &[Journalled::Failed {
                    automation: 9,
                    name: "Porch after motion".into(),
                    problems: vec!["Porch Light: unreachable".into()],
                }],
            )
            .expect("writes runtime failure");

        let entry = store
            .automation_audit(1)
            .expect("reads")
            .pop()
            .expect("one entry");
        assert_eq!(entry.phase, "failed");
        assert_eq!(entry.outcome, "error");
        assert_eq!(entry.detail["problems"][0], "Porch Light: unreachable");
    }
}

use crate::house::automation::unix_now;

/// A cheap stand-in for "is this the same scratch we last wrote".
///
/// Serialized first because `serde_json::Value` is not `Hash` — and because the serialization
/// is what would be written anyway, so nothing is computed here that a write would not.
fn scratch_fingerprint(scratch: &BTreeMap<String, Value>) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    match serde_json::to_string(scratch) {
        Ok(text) => text.hash(&mut hasher),
        // Unserializable scratch cannot be written either, so this only has to be a value that
        // does not accidentally equal a real one.
        Err(_) => u64::MAX.hash(&mut hasher),
    }
    hasher.finish()
}

impl Runtime {
    /// Write everything worth keeping.
    pub fn save(&mut self, store: &Store) -> Result<()> {
        store.save_project(&self.project)?;
        store.save_automations(&self.durable_automations())?;
        store.save_scheduled_actions(self.durable_scheduled_actions())?;
        store.save_scheduled_tasks(self.durable_scheduled_tasks())?;
        store.save_state(self.durable_state())?;
        self.save_scratch(store)?;
        Ok(())
    }

    /// Write the scratch of every device whose scratch has changed since it was last written.
    ///
    /// Split out from [`Self::save`] because the two are needed at different moments. `save`
    /// runs when a request changed the house; scratch changes when a *device answers*, which
    /// happens on the transport pump with no request in sight — a session key derived at
    /// start-up would sit in memory until somebody happened to press something, and be lost
    /// with the process if they did not. So the housekeeping loop calls this on its own.
    ///
    /// Only what changed. This used to write every device on every mutating request, which is
    /// a row per device per button press for values that had not moved — see
    /// [`Runtime::scratch_saved`] for why the comparison is a hash rather than a dirty flag.
    pub fn save_scratch(&mut self, store: &Store) -> Result<()> {
        let devices: Vec<DeviceId> = self.project.devices.iter().map(|d| d.id).collect();
        for device in &devices {
            let Some(inst) = self.instance(*device) else {
                continue;
            };
            let fingerprint = scratch_fingerprint(&inst.scratch);
            if self.scratch_saved.get(device) == Some(&fingerprint) {
                continue;
            }
            let scratch = inst.scratch.clone();
            store.save_scratch(*device, &scratch)?;
            self.scratch_saved.insert(*device, fingerprint);
        }
        // A device removed from the project stops being compared against, so a later device
        // that reuses its id is written rather than mistaken for it.
        self.scratch_saved
            .retain(|device, _| devices.contains(device));
        Ok(())
    }

    /// Restore a saved project. Drivers must already be loaded — a project references them by
    /// id, and a device whose driver is missing is reported rather than silently dropped.
    pub fn restore(&mut self, store: &Store) -> Result<Vec<String>> {
        // Before the early return: a controller with no saved house can still have drivers
        // installed and somebody's chosen levels for them, and losing those on every start of
        // a house that has not been commissioned yet is the case somebody is most likely to be
        // holding a log page open for.
        crate::log::restore(&store.driver_log_levels());
        let Some(project) = store.load_project()? else {
            return Ok(Vec::new());
        };
        let problems = self.replace_project(
            project,
            store.load_automations()?,
            store.load_state()?,
            store.load_scratch()?,
        );
        self.restore_scheduled_actions(store.load_scheduled_actions()?);
        self.restore_scheduled_tasks(store.load_scheduled_tasks()?);
        Ok(problems)
    }

    /// Replace this controller's whole project, whatever it was read from.
    ///
    /// Restoring at start-up and importing a project file are the same operation over two
    /// sources, and they were worth keeping as one: the subtle part is rebuilding an instance
    /// per device with its properties *and* its scratch, and a second copy of that would
    /// eventually rebuild only one of them.
    pub(crate) fn replace_project(
        &mut self,
        mut project: crate::house::project::Project,
        automations: Vec<crate::house::automation::Automation>,
        state: BTreeMap<BindingId, Args>,
        scratch: BTreeMap<DeviceId, BTreeMap<String, Value>>,
    ) -> Vec<String> {
        let mut problems = Vec::new();

        // The one thing dropped on the way in, and it is a refusal rather than a migration: an
        // executable memory is one `upsert_memory` will not accept — a stored "plan" the
        // assistant would later run as commands. A build that let one through is not a reason to
        // honour it now. See CLAUDE.md, "No migrations in the code", for why nothing else here
        // reshapes a project, and `is_executable_memory` for what this refuses.
        let discarded_memories = project.discard_executable_memories();
        if discarded_memories > 0 {
            problems.push(format!(
                "discarded {discarded_memories} executable memor{}",
                if discarded_memories == 1 { "y" } else { "ies" }
            ));
        }

        if project.settings.timezone.trim().is_empty() {
            crate::house::clock::reset();
        } else if let Err(error) = crate::house::clock::configure(&project.settings.timezone) {
            problems.push(format!("house timezone: {error}"));
        }
        for device in &project.devices {
            if !self.driver_loaded(&device.driver_id) {
                problems.push(format!(
                    "{}: driver `{}` is not installed",
                    device.name, device.driver_id
                ));
            }
        }
        // A project import replaces the house rather than merging with it. Waiting commands
        // contain room and binding ids from the old project, so carrying them across could act
        // on an unrelated room whose new id happens to be the same. Startup restoration adds
        // the queue back only after restoring its matching project.
        self.scheduled_actions.clear();
        self.next_scheduled_action = 0;
        self.project = project;

        // Instances are created from the restored project, not from `add_device`.
        for device in self
            .project
            .devices
            .iter()
            .map(|d| d.id)
            .collect::<Vec<_>>()
        {
            let mut inst = crate::driver::Instance::new(device);
            if let Some(s) = scratch.get(&device) {
                inst.scratch = s.clone();
                // What is on disk *is* what was just read, so record it as written. Without
                // this the first pass after every restart rewrites every device's scratch to
                // the value it already held.
                self.scratch_saved.insert(device, scratch_fingerprint(s));
            }
            self.put_instance(device, inst);
            // *Resolved* properties, not the device's own. A Hue bulb keeps only its light id;
            // the bridge address and application key live on the bridge and are inherited.
            // Copying `d.properties` restored a child that had forgotten how to reach its
            // bridge — every hop behind one came back after a restart saying to set the address
            // that was, in fact, already set.
            self.refresh_properties(device);
        }

        self.set_state(state);
        self.restore_dynamic_node_contracts();

        // Adopting replaces; it does not merge. An import that left the previous house's rules
        // in place would leave them pointing at binding ids that now mean different devices.
        self.rules_mut().clear();
        for a in automations {
            let id = a.id;
            self.put_automation(a);
            self.bump_automation_counter(id);
        }

        problems
    }
}

/// The largest single driver-config document.
///
/// A Zigbee node database for a couple of hundred devices is tens of kilobytes; a Z-Wave cache
/// is larger but not unboundedly so. The cap is generous enough never to be met by a working
/// adapter and small enough that meeting it is a bug report rather than a full disk.
pub const CONFIG_MAX: usize = 4 * 1024 * 1024;

impl Store {
    /// Read a driver's configuration for one of its devices.
    pub fn driver_config(&self, driver_id: &str, device: u32) -> Option<serde_json::Value> {
        self.config
            .query_row(
                "SELECT doc FROM driver_config WHERE driver_id = ?1 AND device = ?2",
                rusqlite::params![driver_id, device],
                |row| row.get::<_, String>(0),
            )
            .ok()
            .and_then(|doc| serde_json::from_str(&doc).ok())
    }

    /// Write it back.
    ///
    /// Bounded, because a driver that grows its own configuration without limit would otherwise
    /// grow the project — and the project is what gets exported, backed up and restored. The
    /// refusal is loud: silently keeping the old copy would mean an adapter believing it had
    /// persisted a key it had not.
    pub fn set_driver_config(
        &self,
        driver_id: &str,
        device: u32,
        doc: &serde_json::Value,
    ) -> anyhow::Result<()> {
        let text = serde_json::to_string(doc)?;
        if text.len() > CONFIG_MAX {
            anyhow::bail!(
                "{driver_id} tried to store {} bytes of configuration for device {device}; the \
                 limit is {CONFIG_MAX}",
                text.len()
            );
        }
        self.config.execute(
            "INSERT INTO driver_config (driver_id, device, doc, updated) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (driver_id, device) DO UPDATE SET doc = ?3, updated = ?4",
            rusqlite::params![driver_id, device, text, unix_now()],
        )?;
        Ok(())
    }

    /// Forget it. Called when a device is removed, so a coordinator that is gone does not leave
    /// its network key behind in every future backup.
    pub fn forget_driver_config(&self, driver_id: &str, device: u32) -> anyhow::Result<()> {
        self.config.execute(
            "DELETE FROM driver_config WHERE driver_id = ?1 AND device = ?2",
            rusqlite::params![driver_id, device],
        )?;
        Ok(())
    }

    /// Everything stored, for the export path. Ordered so two exports of the same house are
    /// byte-identical and a diff means something changed.
    pub fn all_driver_config(&self) -> Vec<(String, u32, serde_json::Value)> {
        let mut out = Vec::new();
        let Ok(mut stmt) = self
            .config
            .prepare("SELECT driver_id, device, doc FROM driver_config ORDER BY driver_id, device")
        else {
            return out;
        };
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, u32>(1)?,
                row.get::<_, String>(2)?,
            ))
        });
        if let Ok(rows) = rows {
            for (driver_id, device, doc) in rows.filter_map(Result::ok) {
                if let Ok(v) = serde_json::from_str(&doc) {
                    out.push((driver_id, device, v));
                }
            }
        }
        out
    }
}
