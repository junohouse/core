//! A small HTTP API over the AI tool surface.
//!
//! **Async shell, synchronous core.** `axum` answers the socket, and every route that touches
//! the house hands off to a blocking thread — see [`in_the_house`]. Nothing behind that seam
//! knows tokio exists: dispatch, the rule engine and the drivers are ordinary blocking code,
//! and the driver ABI is `extern \"C\"` and could not be awaited even if they were not.
//!
//! The edge is async because the things at the edge want it — many idle connections, held
//! event streams, and an MCP server that ships as a tower service. The core is synchronous
//! because the work is microseconds of decision behind one lock, and because an `await` in the
//! middle of a state transition is exactly the hazard §0 exists to prevent.
//!
//! **This serves data, not pages.** The configurator is served by the `juno-ui` binary and
//! the resident-facing screen is `webui`, which is why every answer here carries
//! `Access-Control-Allow-Origin`. A controller that has to be restarted to ship a CSS change
//! is a controller that does not get CSS changes, and a bundler has no business in the address
//! space holding the pairing keys.
//!
//! ```text
//!   GET  /health
//!   GET  /house-settings       identity, clock, location and operating mode; POST updates it
//!   GET  /access-codes         write-only household credentials, panel assignments and status
//!   POST /access-codes         create; /assign, /rotate, /reconcile, /remove
//!   POST /geocode/address      resolve one U.S. address through the Census Bureau
//!   GET  /rooms                 every room, with aliases
//!   GET  /room?name=...         the room digest — what the model reads
//!   GET  /context/graph         current nodes plus only CONTAINS, CONNECTS and ABOUT edges
//!   GET  /tools                 tool definitions, OpenAI function-calling shape
//!   GET  /prompt?room=...       the system prompt for a room
//!        &scope=house           the whole-house prompt, for the frontier tier
//!   GET  /ai-system             editable prompt template, resolved fields and tool definitions
//!   POST /ai-system             validate and atomically activate that model-facing configuration
//!   POST /call                  {"name":..., "arguments":{...}, "room":"...", "said":"..."}
//!   POST /calls                 {"room":"...", "calls":[{name, arguments}, …]} — one round trip
//!   POST /calls/guarded         preference-check and execute one deterministic batch atomically
//!   POST /conversation/context  durable, relevance-bounded prompt history and live references
//!   POST /conversation/turn     append one exchange; /forget deliberately removes the thread
//!   GET  /conversations         full retained transcripts and observable processing traces
//!   POST /learned-intents/match|execute  reviewed phrase shortcuts; every execution revalidates
//!   POST /resolutions/record|review      background evidence and conservative compilation
//!   POST /tests/sessions        fork one isolated in-memory test session
//!   DELETE /tests/session       discard the session named by `X-Juno-Test-Session`
//!   POST /mcp                   Model Context Protocol, via the `rmcp` SDK
//!
//!   -- what the house has worked out, and the gate in front of it --
//!   GET  /suggestions           mined routines; /refresh, /accept, /dismiss
//!   GET  /suggestions/unreviewed  waiting for review, with the house, unmet requests and regrets
//!   POST /suggestions/review    a verdict; /propose takes a routine plus a checkable claim
//!   GET  /moment                whether now is a good time to say something unprompted
//!   GET  /notes                 review-gated prose; /context/notes/propose targets graph objects
//!                               and /unreviewed, /review, /forget share the same gate
//!   GET  /automations/regrets   rules the household keeps undoing, with the shape of it
//!   GET  /drivers/check         whether a driver declared itself sensibly
//!   GET  /project               everything the configurator draws
//!   GET  /group/native?group=.. native bridge group status; POST links/creates/synchronizes
//!   GET  /export                the whole house as one file — carries live credentials
//!   GET  /floorplan             the drawn plan; PUT /floorplan replaces it
//!   GET  /scenes                Juno-owned and read-only borrowed provider scenes
//!   POST /scene                 create/update {id?, title, rooms, steps, animation?}
//!   POST /scene/native          status/synchronize/detach a Juno-owned native scene
//!                               current state, /preview and /plan never send, /activate, /remove
//!   GET  /floorplan/underlay    the scan being traced over, as bytes
//!   POST /floorplan/underlay    a PNG or a JPEG, raw; sniffed, capped at 8 MB
//!   DELETE /floorplan/underlay  throw the scan away once the walls are drawn
//!   POST /import                replace this controller's project with an exported one
//!   GET  /drivers               available drivers; POST /drivers/install, /drivers/remove
//!   POST /setup/start           begin a driver's own setup flow; /setup/advance, /setup/adopt
//!   GET  /snapshot              rooms, devices, automations — what webui polls
//!        (no `sensors`: it existed for the deleted dashboard's Simulate button, nothing
//!         read it, and it was bytes on the path a screen polls most)
//!   GET  /events                server-sent events: one line whenever the house changes
//!   GET  /media                 what is playing, and in which rooms
//!   POST /media/play            play a URL in one room or several together
//!   POST /media/join|leave      add a room to a session, or take one out
//!   POST /media/transport       pause, resume or stop a whole session
//!   GET  /artwork?binding=..&i=..  one channel logo, fetched from the device by us
//!   GET  /artwork?app=Netflix       the same service's own artwork, whichever box is playing it
//!   GET  /camera/snapshot?binding=  one camera's picture now, fetched by us with its login
//!   GET  /notifications/image?id=   the picture taken when that notification was raised
//!   GET  /room/background?room= the picture drawn behind one room; POST sets it, DELETE clears
//!   GET  /apps/catalog          every service the catalog knows, for a shelf picker
//!   GET  /apps/shelf            every room's shelf; POST adds or removes one app across rooms
//!   GET  /player/apps?binding=  one box's own installed apps, for the per-box browser
//!   POST /simulate              make a sensor report, for demonstrating a rule
//!   GET  /logs                  the controller's recent diagnostic trail, newest first
//!   GET  /log-levels            how loud each driver is, and which of them may be adjusted
//!   POST /log-levels            {"driver":..., "level": "debug"|null} — null clears the choice
//! ```
//!
//! ponytail: no TLS, no auth. It is a LAN service on a trusted network, and the request rate
//! is "a person talking". Revisit when it fronts the internet — and note that `api::mcp`
//! turns off the SDK's own host check for the same reason, so the two move together.
//! - [`ai`] the assistant's tool surface, and [`mcp`] the same surface as MCP.

pub mod adapter_web;
pub mod ai;
pub mod assistant;

/// Where this controller's own name is kept.
///
/// The store's `meta`, not the project's settings, and the distinction is the point: a project can
/// be carried to another controller or shared between two, and a name that travelled with it would
/// arrive on a box it does not describe. This is a fact about *this machine* — the same category
/// as which port it listens on.
pub const CONTROLLER_NAME: &str = "controller.name";
mod geocode;
pub mod github;
pub mod job;
pub mod mcp;
pub mod site;
pub mod terminal;

use crate::house::project::OverMedia;
use crate::runtime::Runtime;
use parking_lot::Mutex;
use serde_json::{Value, json};
use std::sync::Arc;

fn is_learning_tool(name: &str) -> bool {
    matches!(
        name,
        "upsert_memory" | "forget_memory" | "correct_house" | "correct_room" | "correct_device"
    )
}

fn conversation_evidence(
    req: &Value,
    rt: &Runtime,
    room: Option<crate::house::project::RoomId>,
) -> Option<crate::house::working_memory::MemoryEvidence> {
    use crate::house::working_memory::{EvidenceMessage, EvidenceRole, MemoryEvidence};
    let conversation = req.get("conversation");
    let mut messages: Vec<EvidenceMessage> = conversation
        .and_then(|value| value.get("messages"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|message| {
            if message.get("role").and_then(Value::as_str)? != "user" {
                return None;
            }
            let content = message.get("content").and_then(Value::as_str)?.to_string();
            Some(EvidenceMessage {
                role: EvidenceRole::User,
                content,
            })
        })
        .collect();
    if let Some(said) = req
        .get("said")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let repeated = messages
            .last()
            .is_some_and(|last| last.role == EvidenceRole::User && last.content.trim() == said);
        if !repeated {
            messages.push(EvidenceMessage {
                role: EvidenceRole::User,
                content: said.to_string(),
            });
        }
    }
    if messages.is_empty() {
        return None;
    }
    Some(MemoryEvidence {
        at: crate::house::automation::unix_now(),
        surface: surface_of(req).tag().to_string(),
        person: req
            .get("person")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .map(str::to_string),
        room: room
            .and_then(|id| rt.project.room(id))
            .map(|room| room.key.clone()),
        session_id: conversation
            .and_then(|value| value.get("session_id"))
            .and_then(Value::as_str)
            .map(str::to_string),
        messages,
    })
}

fn memory_subject_matches(
    rt: &Runtime,
    subject: &crate::house::working_memory::MemorySubject,
    room: Option<crate::house::project::RoomId>,
    person: Option<&str>,
    calls: &[Value],
) -> bool {
    use crate::house::working_memory::MemorySubject;
    match subject {
        MemorySubject::House => true,
        MemorySubject::Person(owner) => person.is_some_and(|p| owner.eq_ignore_ascii_case(p)),
        MemorySubject::Room(id) => {
            room == Some(*id)
                || calls.iter().any(|call| {
                    call.get("arguments")
                        .and_then(|a| a.get("room"))
                        .and_then(Value::as_str)
                        .and_then(|name| ai::resolve_room(&rt.project, name).ok())
                        == Some(*id)
                })
        }
        MemorySubject::Device(id) => calls.iter().any(|call| {
            let arguments = call.get("arguments").unwrap_or(&Value::Null);
            let scope = arguments
                .get("room")
                .and_then(Value::as_str)
                .and_then(|name| ai::resolve_room(&rt.project, name).ok())
                .or(room);
            arguments
                .get("device")
                .and_then(Value::as_str)
                .and_then(|name| ai::resolve_device(rt, name, scope).ok())
                .and_then(|binding| rt.project.binding(binding))
                .is_some_and(|binding| binding.device == *id)
        }),
        MemorySubject::Scene(id) => calls.iter().any(|call| {
            let arguments = call.get("arguments");
            let direct = arguments.and_then(|a| a.get("scene"));
            let room_activation = (call.get("name").and_then(Value::as_str)
                == Some("room_command")
                && arguments
                    .and_then(|a| a.get("command"))
                    .and_then(Value::as_str)
                    == Some("activate_scene"))
            .then(|| {
                arguments
                    .and_then(|a| a.get("args"))
                    .and_then(|a| a.get("name"))
            })
            .flatten();
            direct.or(room_activation).is_some_and(|value| {
                value.as_u64() == Some(*id as u64)
                    || value.as_str().is_some_and(|name| {
                        rt.project.scene(*id).is_some_and(|scene| {
                            scene.title.eq_ignore_ascii_case(name)
                                || scene.key.eq_ignore_ascii_case(name)
                        })
                    })
            })
        }),
    }
}

fn clock_minutes(value: &str) -> Option<u32> {
    let (hour, minute) = value.split_once(':')?;
    let hour = hour.parse::<u32>().ok()?;
    let minute = minute.parse::<u32>().ok()?;
    (hour < 24 && minute < 60).then_some(hour * 60 + minute)
}

fn local_time_in_range(range: &[String], now: u32) -> bool {
    let [start, end] = range else {
        return range.is_empty();
    };
    let (Some(start), Some(end)) = (clock_minutes(start), clock_minutes(end)) else {
        return false;
    };
    if start < end {
        now >= start && now < end
    } else {
        now >= start || now < end
    }
}

fn memory_applies(
    call: &Value,
    applies: &crate::house::working_memory::MemoryApplicability,
    daypart: Option<&str>,
) -> bool {
    if !applies.dayparts.is_empty()
        && !daypart.is_some_and(|part| applies.dayparts.iter().any(|v| v == part))
    {
        return false;
    }
    if !applies.time_range.is_empty() {
        let now = crate::house::clock::minute_of_day(crate::house::automation::unix_now());
        if !local_time_in_range(&applies.time_range, now) {
            return false;
        }
    }
    if !applies.tool.is_empty()
        && call.get("name").and_then(Value::as_str) != Some(applies.tool.as_str())
    {
        return false;
    }
    if let Some(command) = &applies.command {
        if call
            .get("arguments")
            .and_then(|a| a.get("command"))
            .and_then(Value::as_str)
            != Some(command.as_str())
        {
            return false;
        }
    }
    true
}

/// Active preference memories that can change how this exact batch should be carried out.
///
/// Kept beside the matching predicates because both the read-only audit endpoint and the guarded
/// command endpoint must make precisely the same decision. If these drift, the fast path can
/// report that a command is safe and execute it under a preference the audit path would find.
fn matching_preference_memories(
    rt: &Runtime,
    calls: &[Value],
    room: Option<crate::house::project::RoomId>,
    person: Option<&str>,
    daypart: Option<&str>,
) -> Vec<Value> {
    use crate::house::working_memory::MemoryKind;
    rt.project
        .active_memories(person)
        .into_iter()
        .filter(|memory| {
            !memory.key.starts_with("intent.")
                && memory.kind == MemoryKind::Preference
                && memory_subject_matches(rt, &memory.subject, room, person, calls)
                && (memory.applies_to.is_empty()
                    || memory.applies_to.iter().any(|applies| {
                        calls
                            .iter()
                            .any(|call| memory_applies(call, applies, daypart))
                    }))
        })
        .map(|memory| {
            json!({
                "id": memory.id, "key": memory.key, "summary": memory.summary,
                "scope": memory.scope, "subject": memory.subject,
                "value": memory.value, "applies_to": memory.applies_to,
                "updated_at": memory.updated_at,
            })
        })
        .collect()
}

#[cfg(test)]
mod memory_routing_tests {
    use super::*;
    use crate::house::working_memory::{MemoryApplicability, MemorySubject};
    use driver_sdk::proxy::ProxyRegistry;

    #[test]
    fn a_wrapped_clock_window_only_applies_during_its_local_minutes() {
        let range = vec!["21:00".to_string(), "05:00".to_string()];
        assert!(local_time_in_range(&range, 22 * 60));
        assert!(local_time_in_range(&range, 4 * 60 + 59));
        assert!(!local_time_in_range(&range, 5 * 60));
        assert!(!local_time_in_range(&range, 12 * 60));
        assert!(!local_time_in_range(&["bad".into(), "05:00".into()], 0));
    }

    #[test]
    fn a_scene_memory_recognizes_the_room_command_used_by_cached_intents() {
        let mut rt = Runtime::new(ProxyRegistry::bundled().expect("bundled proxies"));
        let scene = rt
            .project
            .put_scene("Quiet Evening", Vec::new(), Vec::new());
        let calls = vec![json!({
            "name": "room_command",
            "arguments": {
                "room": "Living Room", "command": "activate_scene",
                "args": {"name": "Quiet Evening"}
            }
        })];
        assert!(memory_subject_matches(
            &rt,
            &MemorySubject::Scene(scene),
            None,
            Some("Sam"),
            &calls,
        ));
        let applies = MemoryApplicability {
            tool: "room_command".into(),
            command: Some("activate_scene".into()),
            field: None,
            dayparts: Vec::new(),
            time_range: Vec::new(),
        };
        assert!(memory_applies(&calls[0], &applies, None));
    }
}

#[derive(Clone, serde::Deserialize)]
struct WrittenScene {
    /// Present when an editor is modifying one exact scene. Capture-style callers omit it and
    /// retain the convenient same-name replacement semantics of `Project::put_scene`.
    #[serde(default)]
    id: Option<crate::house::scene::SceneId>,
    title: String,
    #[serde(default)]
    rooms: Vec<crate::house::project::RoomId>,
    steps: Vec<crate::house::scene::SceneStep>,
    #[serde(default)]
    animation: crate::house::scene::SceneAnimation,
}

fn validate_written_scene(rt: &Runtime, req: &WrittenScene) -> Result<(), String> {
    if req.title.trim().is_empty() {
        return Err("a scene needs a name".into());
    }
    if req.steps.is_empty() {
        return Err("a scene with no steps is not a scene".into());
    }
    if req.animation.palette.len() > 9 {
        return Err("a Hue dynamic palette can contain at most 9 colors".into());
    }
    if req
        .animation
        .speed
        .is_some_and(|speed| !(0.0..=1.0).contains(&speed))
    {
        return Err("scene animation speed must be between 0 and 1".into());
    }
    for color in &req.animation.palette {
        if !(0.0..=1.0).contains(&color.x) || !(0.0..=1.0).contains(&color.y) {
            return Err("scene palette x/y coordinates must be between 0 and 1".into());
        }
        if color
            .brightness
            .is_some_and(|brightness| !(0.0..=100.0).contains(&brightness))
        {
            return Err("scene palette brightness must be between 0 and 100".into());
        }
    }
    for effect in &req.animation.effects {
        if effect.effect.trim().is_empty() {
            return Err("a scene effect needs a name".into());
        }
        if !req.steps.iter().any(|step| step.binding == effect.binding) {
            return Err(format!(
                "effect `{}` targets binding {}, which is not in the scene",
                effect.effect, effect.binding
            ));
        }
    }
    for room in &req.rooms {
        if rt.project.room(*room).is_none() {
            return Err(format!("no room {room}"));
        }
    }
    for step in &req.steps {
        if rt.project.binding(step.binding).is_none() {
            return Err(format!("no binding {}", step.binding));
        }
        let Some(contract) = rt.contract_of(step.binding) else {
            return Err(format!("binding {}'s driver is not loaded", step.binding));
        };
        let Some(proxy) = rt.proxies.get(&contract.proxy_type) else {
            return Err(format!("binding {}'s driver is not loaded", step.binding));
        };
        if let Err(error) = proxy.validate_call(contract, &step.command, &step.args) {
            return Err(format!("binding {}: {error}", step.binding));
        }
    }
    Ok(())
}

fn scene_preview(rt: &Runtime, scene: &crate::house::scene::Scene) -> Value {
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
    rt.project.world.preview_automation(
        &rt.project,
        rt.all_state(),
        &json!({ "name": scene.title, "trigger": [], "condition": [], "action": actions }),
        Some(true),
    )
}

/// Serve without writing anything down. The demo house is rebuilt from code each start, so
/// there is nothing worth keeping; a real controller uses [`serve_with`].
/// The largest request this will read into memory.
///
/// Sized for what actually arrives: a driver package is around a megabyte, and a project
/// exported with its drivers bundled in is a few tens. Generous enough not to be met in
/// normal use, small enough that meeting it is not fatal.
const MAX_BODY: usize = 128 * 1024 * 1024;

pub fn serve(rt: Arc<Mutex<Runtime>>, addr: &str) -> std::io::Result<()> {
    serve_with(rt, addr, None)
}

/// Serve, persisting after anything that changes the house.
///
/// The store matters more than it looks. A device's properties are where a driver keeps what
/// it was issued at setup — a Caséta client certificate, a HomeKit long-term key. Losing those
/// is not "re-run the wizard": the accessory still believes it is paired, and on HomeKit,
/// which allows exactly one controller, the only way back is a factory reset of the
/// accessory. So a controller that can pair must be a controller that can save.
pub fn serve_with(
    rt: Arc<Mutex<Runtime>>,
    addr: &str,
    store: Option<Arc<Mutex<crate::house::store::Store>>>,
) -> std::io::Result<()> {
    // The runtime is built here rather than by the caller, so `main` and every test call this
    // exactly as they did when it was blocking. Async is an edge concern — see the note at the
    // top of this module — and the fewer places that have to know about it, the better.
    let tokio = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    tokio.block_on(serve_async(rt, addr, store))
}

/// Shared by every request, cheaply cloned.
#[derive(Clone)]
pub(crate) struct App {
    pub(crate) rt: Arc<Mutex<Runtime>>,
    pub(crate) io: Arc<Mutex<crate::transport::Io>>,
    pub(crate) survey: Arc<Mutex<crate::discovery::survey::SurveyCache>>,
    pub(crate) renders: Arc<Mutex<Renders>>,
    /// Work too slow to answer inside a request — see [`job`].
    pub(crate) jobs: Arc<job::Jobs>,
    pub(crate) store: Option<Arc<Mutex<crate::house::store::Store>>>,
    /// Request-scoped simulated houses. Each carries its own runtime, transport and SQLite copy,
    /// selected only by `X-Juno-Test-Session`; the untagged runtime keeps operating normally.
    test_sessions: Arc<Mutex<std::collections::BTreeMap<String, TestSession>>>,
    /// Latest revision of the house. Runtime writes this at the same instant it commits a
    /// state change; every held SSE connection awaits it rather than probing the runtime.
    pub(crate) revisions: tokio::sync::watch::Sender<u64>,
}

struct TestSession {
    rt: Arc<Mutex<Runtime>>,
    io: Arc<Mutex<crate::transport::Io>>,
    store: Arc<Mutex<crate::house::store::Store>>,
    renders: Arc<Mutex<Renders>>,
    created_at: i64,
    last_used: std::time::Instant,
}

#[derive(Clone)]
struct RequestTarget {
    rt: Arc<Mutex<Runtime>>,
    io: Arc<Mutex<crate::transport::Io>>,
    store: Option<Arc<Mutex<crate::house::store::Store>>>,
    renders: Arc<Mutex<Renders>>,
}

const TEST_SESSION_HEADER: &str = "x-juno-test-session";
const TEST_SESSION_TTL: std::time::Duration = std::time::Duration::from_secs(30 * 60);

impl App {
    fn live_target(&self) -> RequestTarget {
        RequestTarget {
            rt: Arc::clone(&self.rt),
            io: Arc::clone(&self.io),
            store: self.store.clone(),
            renders: Arc::clone(&self.renders),
        }
    }

    fn target(&self, session: Option<&str>) -> Result<RequestTarget, String> {
        let Some(id) = session.map(str::trim).filter(|id| !id.is_empty()) else {
            return Ok(self.live_target());
        };
        let mut sessions = self.test_sessions.lock();
        sessions.retain(|_, session| session.last_used.elapsed() < TEST_SESSION_TTL);
        let session = sessions
            .get_mut(id)
            .ok_or_else(|| "that test session does not exist or has expired".to_string())?;
        session.last_used = std::time::Instant::now();
        Ok(RequestTarget {
            rt: Arc::clone(&session.rt),
            io: Arc::clone(&session.io),
            store: Some(Arc::clone(&session.store)),
            renders: Arc::clone(&session.renders),
        })
    }

    fn begin_test_session(&self) -> Result<Value, String> {
        // Release the house before copying SQLite. The two snapshots can be a few milliseconds
        // apart, which is preferable to delaying a real wall press behind a large history copy;
        // each source is internally consistent and the fork is isolated from this point on.
        let (isolated_runtime, live_testing_mode) = {
            let runtime = self.rt.lock();
            (runtime.fork_for_test(), runtime.testing_mode())
        };
        let isolated_store = match self.store.as_ref() {
            Some(persistent) => persistent
                .lock()
                .fork_for_test()
                .map_err(|error| error.to_string())?,
            None => crate::house::store::Store::memory().map_err(|error| error.to_string())?,
        };

        let id = uuid::Uuid::new_v4().to_string();
        let created_at = crate::house::automation::unix_now();
        let session = TestSession {
            rt: Arc::new(Mutex::new(isolated_runtime)),
            io: Arc::new(Mutex::new(crate::transport::Io::new())),
            store: Arc::new(Mutex::new(isolated_store)),
            renders: Arc::new(Mutex::new(Renders::default())),
            created_at,
            last_used: std::time::Instant::now(),
        };
        let mut sessions = self.test_sessions.lock();
        sessions.retain(|_, session| session.last_used.elapsed() < TEST_SESSION_TTL);
        sessions.insert(id.clone(), session);
        drop(sessions);
        Ok(json!({
            "ok": true,
            "session_id": id,
            "token": id,
            "header": TEST_SESSION_HEADER,
            "testing_mode": true,
            "live_testing_mode": live_testing_mode,
            "created_at": created_at,
            "expires_in_seconds": TEST_SESSION_TTL.as_secs(),
        }))
    }

    fn end_test_session(&self, id: &str) -> Value {
        let live_testing_mode = self.rt.lock().testing_mode();
        let removed = self.test_sessions.lock().remove(id.trim()).is_some();
        json!({
            "ok": removed,
            "ended": removed,
            "restored": removed,
            "testing_mode": false,
            "live_testing_mode": live_testing_mode,
            "error": (!removed).then_some("that test session does not exist or has expired"),
        })
    }

    fn test_session_status(&self, id: &str) -> Value {
        let live_testing_mode = self.rt.lock().testing_mode();
        let mut sessions = self.test_sessions.lock();
        sessions.retain(|_, session| session.last_used.elapsed() < TEST_SESSION_TTL);
        match sessions.get_mut(id.trim()) {
            Some(session) => {
                session.last_used = std::time::Instant::now();
                json!({
                    "ok": true,
                    "session_id": id,
                    "testing_mode": true,
                    "live_testing_mode": live_testing_mode,
                    "created_at": session.created_at,
                    "expires_in_seconds": TEST_SESSION_TTL.as_secs(),
                })
            }
            None => json!({ "error": "that test session does not exist or has expired" }),
        }
    }
}

async fn serve_async(
    rt: Arc<Mutex<Runtime>>,
    addr: &str,
    store: Option<Arc<Mutex<crate::house::store::Store>>>,
) -> std::io::Result<()> {
    let revision = rt.lock().revision();
    let (revisions, _) = tokio::sync::watch::channel(revision);
    {
        let sender = revisions.clone();
        rt.lock().listen_for_revisions(move |revision| {
            // Retain the first update even if no screen is connected. A later subscriber gets
            // the current revision in its opening SSE frame instead of having to poll to catch
            // up.
            sender.send_replace(revision);
        });
    }
    let app = App {
        rt: Arc::clone(&rt),
        io: Arc::new(Mutex::new(crate::transport::Io::new())),
        // The last network scan. Shared rather than per-request so the configurator gets an
        // answer the moment it asks, and one scan serves everyone looking at the same page.
        survey: Arc::new(Mutex::new(Default::default())),
        // Rendered once per change, handed out to everyone who asks — see `Renders`.
        renders: Arc::new(Mutex::new(Renders::default())),
        jobs: Arc::new(job::Jobs::default()),
        store: store.clone(),
        test_sessions: Arc::new(Mutex::new(std::collections::BTreeMap::new())),
        revisions,
    };

    // A crashed browser or killed benchmark cannot leak its private runtime indefinitely. This
    // registry is independent of the live house, so expiry only drops memory; no restore or
    // physical reconnection is involved.
    {
        let sessions = Arc::clone(&app.test_sessions);
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(std::time::Duration::from_secs(60));
                sessions
                    .lock()
                    .retain(|_, session| session.last_used.elapsed() < TEST_SESSION_TTL);
            }
        });
    }

    // Devices push as well as answer — a wall dimmer press, a receiver's front panel. Without
    // something reading the open sockets, the house only ever learns what it did itself.
    //
    // A plain thread, not a task: everything it calls is synchronous, and the whole point of
    // the split is that the core stays that way.
    {
        let (rt, io, store) = (Arc::clone(&rt), Arc::clone(&app.io), store.clone());
        std::thread::spawn(move || housekeeping_loop(rt, io, store));
    }
    // Protocol adapters already provide a pushed stream. Wait for that stream separately from
    // the short housekeeping cadence used for scheduled rules and genuinely polled protocols,
    // so a Zigbee AP report is applied and forwarded to SSE as soon as its pipe line arrives.
    {
        let wake = rt.lock().adapter_waker();
        let rt = Arc::clone(&rt);
        std::thread::spawn(move || adapter_event_loop(rt, wake));
    }

    // What is out of date, once, on the way up.
    //
    // On its own thread because it is a network fetch and the controller must be answering
    // before it finishes — a registry that is slow or gone would otherwise hold up the house
    // starting, to answer a question nobody is waiting on.
    {
        let rt = Arc::clone(&rt);
        std::thread::spawn(move || check_for_updates(&rt, false));
    }

    // Repositories this house follows on GitHub, looked at hourly — see `github`. Read before
    // the first look, and only with a store: a controller with nowhere to keep a link has none.
    if let Some(store) = store.clone() {
        crate::driver::github::load(&store.lock());
        let rt = Arc::clone(&rt);
        std::thread::spawn(move || {
            // The first look only installs what is new: the check above is already taking
            // newer builds of everything installed, linked or not, and two of them at once
            // would be two downloads racing into one directory.
            let mut first = true;
            loop {
                github::sync(&rt, &store);
                if !first {
                    check_for_updates(&rt, true);
                }
                first = false;
                std::thread::sleep(std::time::Duration::from_secs(3600));
            }
        });
    }

    // Keep looking. A bridge is plugged in while nobody is on the Discovery pane, and until
    // this existed the house only learned about it if somebody happened to open that pane and
    // press a button. Anything new and actionable raises a notification, which is a view like
    // every other one — see `Runtime::notify_user`.
    {
        let (rt, survey) = (Arc::clone(&rt), Arc::clone(&app.survey));
        std::thread::spawn(move || {
            loop {
                // Whatever this controller was started on. Beta is opt-in and never the
                // default, but a controller that opted in has opted the survey in too — the
                // alternative is a house whose background discovery quietly reads a different
                // catalog from the one its installer chose.
                let beta = crate::driver::catalog::Channel::configured()
                    == crate::driver::catalog::Channel::Beta;
                start_scan_with(&rt, &survey, beta, true);
                std::thread::sleep(crate::discovery::survey::EVERY);
            }
        });
    }

    let router = axum::Router::new()
        // A turn of conversation, relayed to the AI server — see `assistant`. Its own route
        // because `route` runs under the house lock and a model takes seconds to answer; this
        // reads nothing from the project and must never hold it.
        .route(
            "/ask",
            axum::routing::post(assistant::ask).fallback(json_route),
        )
        .route("/events", axum::routing::get(events_route))
        .route("/control", axum::routing::get(control_route))
        .route("/artwork", axum::routing::get(artwork_route))
        .route(
            "/camera/snapshot",
            axum::routing::get(camera_snapshot_route),
        )
        .route(
            "/notifications/image",
            axum::routing::get(notification_image_route),
        )
        .route("/export", axum::routing::get(export_route))
        // Bytes, not JSON, so it cannot live in `route` — and a GET, so bypassing `settle` is
        // right rather than merely convenient: nothing about handing a picture back changes the
        // house, and `settle` would rewrite the whole project document for every read.
        //
        // `.fallback` and not just `.get`: registering a path here takes it out of the router's
        // own fallback entirely, so without this the POST and the DELETE below answer 405 from
        // axum before `route` is ever asked. The one path in the app whose verbs are split across
        // both halves, and the failure is a method-not-allowed with no line of ours in it.
        .route(
            "/room/background",
            axum::routing::get(room_background_route).fallback(json_route),
        )
        .route(
            "/floorplan/underlay",
            axum::routing::get(underlay_route).fallback(json_route),
        )
        // A websocket, so it cannot go through `route`, which answers with one JSON object.
        // Core relays it to `netmon` because a browser cannot set that agent's Authorization
        // header — see `terminal`.
        .route("/terminal", axum::routing::get(terminal::route))
        // An adapter's own screen, carried by the controller. Bytes and a websocket rather than
        // one JSON object, so it cannot live in `route` — and two paths because `{*rest}` will
        // not match an empty one, which is exactly the case the redirect in there is about.
        // Three, because `{*rest}` will not match an empty one: `/adapter/web/1` redirects,
        // `/adapter/web/1/` is the page itself, and the wildcard is everything the page asks for.
        .route(
            "/adapter/web/{device}",
            axum::routing::any(adapter_web::page),
        )
        .route(
            "/adapter/web/{device}/",
            axum::routing::any(adapter_web::page),
        )
        .route(
            "/adapter/web/{device}/ws",
            axum::routing::get(adapter_web::socket),
        )
        .route(
            "/adapter/web/{device}/{*rest}",
            axum::routing::any(adapter_web::asset),
        )
        // Tagged browser reads carry a custom header and therefore preflight. Their OPTIONS
        // request must reach the same CORS responder as the catch-all routes.
        .route(
            "/project",
            axum::routing::get(project_route).fallback(json_route),
        )
        .route(
            "/snapshot",
            axum::routing::get(snapshot_route).fallback(json_route),
        )
        .nest_service(
            "/mcp",
            crate::api::mcp::service(Arc::clone(&rt), Arc::clone(&app.io), store.clone()),
        )
        // Everything else is `route`, which answers with one JSON object and has not had to
        // change: the edge became async, the surface did not.
        .fallback(json_route)
        .with_state(app);

    let listener = tokio::net::TcpListener::bind(addr).await?;
    let stopping = Arc::clone(&rt);
    // Stops on Ctrl-C or `docker stop` rather than being killed where it stands.
    //
    // What that buys is not a tidier log line: `main` holds a guard whose `Drop` kills the
    // configurator it started, and a process terminated by a signal never runs it. The
    // configurator then outlives its controller, goes on holding port 7421, and forwards to
    // something that is gone — so the *next* controller starts beside a listener that answers
    // every request with a 502. Returning from here is what lets the guard run.
    axum::serve(listener, router)
        .with_graceful_shutdown(async move {
            let interrupt = tokio::signal::ctrl_c();
            #[cfg(unix)]
            {
                let mut term =
                    match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
                    {
                        Ok(term) => term,
                        // No handler is worse than no shutdown, but not by much: fall back to
                        // waiting on Ctrl-C alone rather than refusing to serve.
                        Err(_) => {
                            return {
                                let _ = interrupt.await;
                            };
                        }
                    };
                tokio::select! {
                    _ = interrupt => {}
                    _ = term.recv() => {}
                }
            }
            #[cfg(not(unix))]
            let _ = interrupt.await;

            // Graceful means "let requests in flight finish", and one of them never will: the
            // configurator holds an event stream open for as long as a browser tab is looking
            // at the house. So a signalled controller waited politely and forever — Ctrl-C did
            // nothing at all until the last tab was closed, which is indistinguishable from
            // ignoring the signal.
            //
            // A short grace, then go. Anything still connected after this is a stream, not
            // work worth waiting on.
            //
            // Stopping the adapters on the way out, explicitly. `std::process::exit` runs no
            // destructors, so the guard that would have done it — `Adapter::drop` — never
            // fires on this path, and a Node process holding a Zigbee radio was left behind on
            // every signalled shutdown. Three of them were found at 100% of a CPU each,
            // running out of plugin directories that had since been deleted.
            // A backstop under the backstop. Stopping the adapters takes the runtime lock and
            // then each adapter's, and a shutdown that can hang is not a shutdown — which is
            // the exact bug this whole path exists to fix, one process further down. Whatever
            // happens above, this ends it.
            std::thread::spawn(|| {
                std::thread::sleep(std::time::Duration::from_secs(8));
                std::process::exit(0);
            });

            let leaving = Arc::clone(&stopping);
            tokio::spawn(async move {
                tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
                // `try_lock` rather than `lock`: this is the path taken when something is
                // already wedged, and blocking here would trade an orphaned adapter for a
                // controller that never exits at all. A few attempts, then go regardless —
                // adapters that survive stop themselves when they notice they are orphans.
                for _ in 0..10 {
                    if let Some(mut rt) = leaving.try_lock_for(std::time::Duration::from_millis(50))
                    {
                        rt.adapters.stop_all();
                        break;
                    }
                }
                std::process::exit(0);
            });
        })
        .await
}

/// Everything that reads or writes the house happens on a blocking thread.
///
/// This is the seam between the async edge and the synchronous core. Nothing behind it knows
/// tokio exists — dispatch, the rule engine and the drivers are all ordinary blocking code, and
/// the driver ABI is `extern "C"` and could not be awaited even if they were not. Running it on
/// an executor thread would stall every other connection the moment a device was slow.
pub(crate) async fn in_the_house<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    tokio::task::spawn_blocking(f)
        .await
        .expect("the house panicked while answering a request")
}

fn cors(mut response: axum::response::Response) -> axum::response::Response {
    let headers = response.headers_mut();
    headers.insert(
        axum::http::header::ACCESS_CONTROL_ALLOW_ORIGIN,
        axum::http::HeaderValue::from_static("*"),
    );
    // Answered on every response, not only the preflight, because a browser that has to ask
    // twice is a browser that waits twice — and these are two fixed strings.
    headers.insert(
        axum::http::header::ACCESS_CONTROL_ALLOW_METHODS,
        axum::http::HeaderValue::from_static("GET, POST, PUT, DELETE, OPTIONS"),
    );
    headers.insert(
        axum::http::header::ACCESS_CONTROL_ALLOW_HEADERS,
        axum::http::HeaderValue::from_static("content-type, x-juno-test-session"),
    );
    // A preflight is not free: without this a browser re-asks before every single call, which
    // on a screen polling a snapshot doubles the request count for nothing. A day is the
    // longest most browsers will honour anyway.
    headers.insert(
        axum::http::header::ACCESS_CONTROL_MAX_AGE,
        axum::http::HeaderValue::from_static("86400"),
    );
    response
}

fn requested_test_session(headers: &axum::http::HeaderMap) -> Result<Option<String>, &'static str> {
    headers
        .get(TEST_SESSION_HEADER)
        .map(|value| {
            let value = value
                .to_str()
                .map_err(|_| "x-juno-test-session must contain a session id")?
                .trim();
            (!value.is_empty())
                .then(|| value.to_string())
                .ok_or("x-juno-test-session must contain a session id")
        })
        .transpose()
}

pub(crate) fn json_body(status: u16, body: String) -> axum::response::Response {
    use axum::response::IntoResponse;
    cors(
        (
            axum::http::StatusCode::from_u16(status).unwrap_or(axum::http::StatusCode::OK),
            [(axum::http::header::CONTENT_TYPE, "application/json")],
            body,
        )
            .into_response(),
    )
}

/// The catch-all: everything `route` answers.
async fn json_route(
    axum::extract::State(app): axum::extract::State<App>,
    request: axum::extract::Request,
) -> axum::response::Response {
    let method = request.method().as_str().to_string();
    let uri = request.uri().clone();
    let test_session = match requested_test_session(request.headers()) {
        Ok(session) => session,
        Err(error) => return json_body(400, json!({ "error": error }).to_string()),
    };

    // A preflight, answered here rather than in `route`.
    //
    // Every screen served from somewhere other than the controller is cross-origin, and a
    // `content-type: application/json` on a POST is enough to make a browser ask permission
    // first. Without this that question reaches `route`, which has no `OPTIONS` arm and answers
    // a 404 — so the browser refuses to send the real request and the page reports the
    // controller as unreachable while `curl` from the same box works perfectly. That is a
    // genuinely horrible thing to debug from a television.
    //
    // It is deliberately before `to_bytes` and before `settle`: a preflight carries no body and
    // must not touch the house. Answering it is a statement about what this port allows, not an
    // act on anything.
    if method == "OPTIONS" {
        use axum::response::IntoResponse;
        return cors(axum::http::StatusCode::NO_CONTENT.into_response());
    }

    let body = match axum::body::to_bytes(request.into_body(), MAX_BODY).await {
        Ok(bytes) => bytes,
        // A claimed length is not a promise. Allocating whatever a client says it is about to
        // send is how a typo in a header becomes an out-of-memory kill.
        Err(_) => {
            return json_body(
                413,
                json!({ "error": format!("body exceeds the {MAX_BODY} byte limit") }).to_string(),
            );
        }
    };

    let value = in_the_house(move || {
        let path = uri.path().to_string();
        let query = uri.query().unwrap_or("").to_string();
        let param = |key: &str| {
            form_urlencoded::parse(query.as_bytes())
                .find(|(k, _)| k == key)
                .map(|(_, v)| v.into_owned())
        };
        // Session lifecycle always addresses the live registry. The session header selects a
        // house only after these arms, so deleting a session never needs to lock the runtime it
        // is in the process of dropping.
        match (method.as_str(), path.as_str()) {
            ("POST", "/tests/sessions") | ("POST", "/tests/project/begin") => {
                return app
                    .begin_test_session()
                    .unwrap_or_else(|error| json!({ "error": error }));
            }
            ("GET", "/tests/session") => {
                return test_session
                    .as_deref()
                    .map(|id| app.test_session_status(id))
                    .unwrap_or_else(|| json!({ "error": "x-juno-test-session is required" }));
            }
            ("DELETE", "/tests/session") => {
                return test_session
                    .as_deref()
                    .map(|id| app.end_test_session(id))
                    .unwrap_or_else(|| json!({ "error": "x-juno-test-session is required" }));
            }
            // Compatibility cleanup for a runner interrupted during migration. New clients use
            // DELETE plus the header; the old token is the same opaque session id.
            ("POST", "/tests/project/restore") => {
                let id = serde_json::from_slice::<Value>(&body)
                    .ok()
                    .and_then(|value| {
                        value
                            .get("token")
                            .and_then(Value::as_str)
                            .map(str::to_string)
                    })
                    .or_else(|| test_session.clone());
                return id
                    .as_deref()
                    .map(|id| app.end_test_session(id))
                    .unwrap_or_else(|| json!({ "error": "test session id is required" }));
            }
            _ => {}
        }

        let target = match app.target(test_session.as_deref()) {
            Ok(target) => target,
            Err(error) => return json!({ "error": error }),
        };
        let was_testing = target.rt.lock().testing_mode();
        let answer = route(
            &target.rt,
            &app.survey,
            &app.jobs,
            target.store.as_ref(),
            &method,
            &path,
            &param,
            &body,
        );
        let is_testing = target.rt.lock().testing_mode();
        if was_testing != is_testing {
            // Drop every held TCP/WebSocket/SSE session immediately. Runtime has already
            // stopped adapters and cleared queued output. Replacing Io closes the remaining
            // bridge sockets when entering; when leaving, `set_testing_mode` has queued each
            // driver's startup hook, and `settle` opens those streams on this fresh transport.
            // Detect the transition rather than one route name because House Settings can
            // change Testing Mode through `/house-settings` as well.
            *target.io.lock() = crate::transport::Io::new();
        }
        // Most POSTs mutate the house. These are query/operational-store POSTs: they use a body to
        // keep private text out of URLs or write their own SQLite document, and must not bump the
        // house revision or rewrite the project merely because somebody continued a chat.
        let non_project_post = matches!(
            path.as_str(),
            "/geocode/address"
                | "/prompt"
                | "/ai-system"
                | "/memories/match"
                | "/learned-intents/match"
                // The learned allowlist contains only live-state commands and existing scene
                // recall. Core still settles device/journal state, but no project can change.
                | "/learned-intents/execute"
                | "/learned-intents/forget"
                | "/resolutions/record"
                | "/resolutions/review"
                | "/conversation/context"
                | "/conversation/turn"
                | "/conversation/forget"
                // A voice endpoint moving between listening and speaking several times a turn is
                // live state, not a change to the house. It still bumps the revision — that is
                // what puts it on the screen in the room — but rewriting the project for it would
                // put a SQLite write under every sentence anybody says.
                | "/voice/state"
        );
        let changed = method != "GET" && !non_project_post;
        settle(&target.rt, &target.io, target.store.as_ref(), changed);
        answer
    })
    .await;

    json_body(200, value.to_string())
}

async fn project_route(
    axum::extract::State(app): axum::extract::State<App>,
    headers: axum::http::HeaderMap,
) -> axum::response::Response {
    let session = match requested_test_session(&headers) {
        Ok(session) => session,
        Err(error) => return json_body(400, json!({ "error": error }).to_string()),
    };
    let body = in_the_house(move || match app.target(session.as_deref()) {
        Ok(target) => rendered(&target.renders, &target.rt, Which::Project, project_json),
        Err(error) => json!({ "error": error }).to_string().into(),
    })
    .await;
    json_body(200, body.to_string())
}

async fn snapshot_route(
    axum::extract::State(app): axum::extract::State<App>,
    headers: axum::http::HeaderMap,
) -> axum::response::Response {
    let session = match requested_test_session(&headers) {
        Ok(session) => session,
        Err(error) => return json_body(400, json!({ "error": error }).to_string()),
    };
    let body = in_the_house(move || match app.target(session.as_deref()) {
        Ok(target) => rendered(&target.renders, &target.rt, Which::Snapshot, snapshot),
        Err(error) => json!({ "error": error }).to_string().into(),
    })
    .await;
    json_body(200, body.to_string())
}

/// A project archive is a zip, so it cannot go through `route`, which answers with JSON. The
/// filename is set here rather than left to the browser: a download called `export` with no
/// extension is one nobody can open six months later.
async fn export_route(
    axum::extract::State(app): axum::extract::State<App>,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    let archive = in_the_house(move || {
        let rt = app.rt.lock();
        // Runtime first and the store second, the order every other pair of locks in this file
        // takes them in. The picture is not on the `Runtime` — it is a row in `config.db`, for the
        // reason `Underlay`'s doc gives — so the export has to be handed it.
        let held = app.store.as_ref().map(|s| s.lock());
        let picture = held.as_ref().and_then(|s| s.load_underlay().ok()).flatten();
        rt.export_archive(picture)
    })
    .await;
    match archive {
        Ok(bytes) => {
            let name = format!(
                "juno-{}.junoproj",
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0)
            );
            cors(
                (
                    [
                        (
                            axum::http::header::CONTENT_TYPE,
                            "application/zip".to_string(),
                        ),
                        (
                            axum::http::header::CONTENT_DISPOSITION,
                            format!("attachment; filename=\"{name}\""),
                        ),
                    ],
                    bytes,
                )
                    .into_response(),
            )
        }
        Err(e) => json_body(500, json!({ "error": e.to_string() }).to_string()),
    }
}

/// The scan somebody is tracing the plan over, handed back as the bytes that were uploaded.
///
/// `nosniff` is the load-bearing header and not a formality. This is client-supplied content served
/// from core's own origin — the origin holding every pairing key in the house — on a service with
/// no auth and `Access-Control-Allow-Origin: *`. `Store::save_underlay` is what makes the stored
/// type honest; this stops a browser from disagreeing with it and content-sniffing its way to
/// treating the same bytes as HTML. Both halves, because either alone is a bypass.
/// Say that a room's photograph is no longer the one a screen may already be showing.
///
/// The bytes live in `config.db` and the URL that serves them carries no version, so a screen
/// that painted the picture once has nothing to tell it the installer has just chosen another —
/// and on the OSD that is a background applied when the room opened and not read again. This is
/// that number, kept on the room and riding out with the next snapshot. No save here: every
/// non-GET route settles and persists.
fn bump_background(rt: &Arc<Mutex<Runtime>>, room: u32) {
    if let Some(r) = rt.lock().project.rooms.iter_mut().find(|r| r.id == room) {
        r.background = r.background.wrapping_add(1);
    }
}

/// The photograph drawn behind one room, on the screens people live with.
///
/// Same shape as [`underlay_route`] and same reasoning about `nosniff`: these are bytes somebody
/// uploaded, served from the origin that holds every pairing key in the house.
///
/// 404 is an ordinary answer here rather than an error — most rooms have no picture — and it is
/// what the screens read: they ask for one unconditionally and hide the element if none comes,
/// so nothing has to keep a flag in step with the bytes.
async fn room_background_route(
    axum::extract::State(app): axum::extract::State<App>,
    axum::extract::Query(q): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    let Some(room) = q.get("room").and_then(|r| r.parse::<u32>().ok()) else {
        return json_body(400, json!({ "error": "room is required" }).to_string());
    };
    let found = in_the_house(move || {
        app.store
            .as_ref()
            .and_then(|s| s.lock().load_room_background(room).ok())
            .flatten()
    })
    .await;
    match found {
        Some((mime, bytes)) => cors(
            (
                [
                    (axum::http::header::CONTENT_TYPE, mime),
                    (
                        axum::http::header::X_CONTENT_TYPE_OPTIONS,
                        "nosniff".to_string(),
                    ),
                    // Replaced in place by the next upload, with nothing in the URL to say which
                    // version this is — so a cached copy is last week's picture behind this
                    // week's room and no way to tell from the screen.
                    (axum::http::header::CACHE_CONTROL, "no-cache".to_string()),
                ],
                bytes,
            )
                .into_response(),
        ),
        None => json_body(
            404,
            json!({ "error": "this room has no picture" }).to_string(),
        ),
    }
}

async fn underlay_route(
    axum::extract::State(app): axum::extract::State<App>,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    let found = in_the_house(move || {
        app.store
            .as_ref()
            .and_then(|s| s.lock().load_underlay().ok())
            .flatten()
    })
    .await;
    match found {
        Some((mime, bytes)) => cors(
            (
                [
                    (axum::http::header::CONTENT_TYPE, mime),
                    (
                        axum::http::header::X_CONTENT_TYPE_OPTIONS,
                        "nosniff".to_string(),
                    ),
                    // The picture is replaced in place by the next upload and the plan that points
                    // at it is not versioned, so a cached copy is a traced-over wall in the wrong
                    // place with nothing on screen saying why.
                    (axum::http::header::CACHE_CONTROL, "no-cache".to_string()),
                ],
                bytes,
            )
                .into_response(),
        ),
        None => json_body(
            404,
            json!({ "error": "nothing is being traced over" }).to_string(),
        ),
    }
}

/// Discovery rows for everything a driver has said it can see.
///
/// The second stage of discovery — see [`driver_sdk::HostCall::Offers`]. The first is
/// declarative and built into core, matching what the registry says every driver answers to,
/// and it can only find hardware that speaks on a network. This is what a driver knows once it
/// is set up and talking to its own bridge, which for a bulb paired in the Hue app is the only
/// thing that will ever know.
///
/// Shaped as ordinary sightings because that is what they are, and because the pane already
/// knows how to draw one. `address` is the row's identity and has to be stable and unique
/// across both stages: a mesh node has no address at all, and a bulb behind a bridge has none
/// either, so it is the reporting device and the thing's own id — which is exactly what makes
/// a row addressable by the Add button afterwards.
fn reported_finds(rt: &Runtime) -> Vec<Value> {
    let name_of = |device: u32| {
        rt.project
            .device(device)
            .map(|d| d.name.clone())
            .unwrap_or_else(|| format!("device {device}"))
    };

    let mut out: Vec<Value> = Vec::new();

    // Devices with drivers of their own, behind the bridge that reported them.
    for (reporter, candidate) in rt.offered_devices() {
        out.push(json!({
            "name": candidate.label,
            "address": format!("offer:{reporter}:{}", candidate.label),
            "via": "bridge",
            "service": name_of(reporter),
            "installed": candidate.driver_id,
            "reported_by": reporter,
            "offer": candidate,
            "announced": candidate.properties.iter()
                .filter(|(_, v)| v.is_string() || v.is_number() || v.is_boolean())
                .map(|(k, v)| (k.clone(), v.as_str().map(str::to_string)
                    .unwrap_or_else(|| v.to_string())))
                .collect::<std::collections::BTreeMap<_, _>>(),
        }));
    }

    // Mesh nodes, which have no driver of their own and are driven through their coordinator.
    for (driver, nodes) in rt.pending_nodes() {
        for (coord, node) in nodes {
            out.push(json!({
                "name": node.name,
                "address": format!("node:{coord}:{}", node.node),
                "via": "bridge",
                "service": name_of(*coord),
                "installed": driver,
                "reported_by": coord,
                "node": node.node,
                "announced": {
                    "model": node.model,
                    "manufacturer": node.manufacturer,
                    "kind": node.kind,
                },
                "room": node.room,
            }));
        }
    }
    out
}

/// The 50 ms tick: decide, then act with nothing held.
///
/// Synchronous on purpose and not a tokio task — see [`in_the_house`].
fn housekeeping_loop(
    rt: Arc<Mutex<Runtime>>,
    io: Arc<Mutex<crate::transport::Io>>,
    store: Option<Arc<Mutex<crate::house::store::Store>>>,
) {
    let mut housekeeping = Housekeeping::default();
    loop {
        // A physical control is an edge, so this is a user-visible latency budget rather than a
        // housekeeping preference. Fifty milliseconds stays cheap for the in-memory no-op path
        // while keeping the controller below the threshold where a wall switch feels detached.
        std::thread::sleep(std::time::Duration::from_millis(50));
        let scheduled_changed = {
            // Deciding only: all of this is in-memory bookkeeping, so the lock is held for
            // microseconds. Anything that touches a network is below, with it released.
            let mut rt = rt.lock();
            // Ask whatever is due where it stands. A thermostat behind a cloud API or a
            // HomeKit session has no other way to tell us someone changed it at the wall.
            rt.poll_due();
            // A rule set for 07:00 has nothing to wait for but the clock.
            rt.tick_schedules();
            // And one waiting for a room to stay empty has nothing to wait for but the room
            // staying empty.
            rt.tick_timers();
            // A driver that asked to be woken — how long a keypad button has been held is a
            // question no driver can answer on its own. See `HostCall::After`.
            rt.tick_wakeups();
            // An announcement that nobody acknowledged comes down on its own.
            rt.expire_notifications();
            // And a long fade has nothing to wait for but its next leg.
            let legs = rt.tick_ramps();
            rt.fire(&legs);
            // A person-requested one-shot action has the same clock owner, but is durable and
            // deliberately not represented as a standing automation.
            let scheduled_changed = rt.tick_scheduled_actions() | rt.tick_scheduled_tasks();
            // Reconcile the project's media outputs into Music Assistant. Doing this here rather
            // than only on project changes also repairs an endpoint that comes back online.
            rt.publish_services();
            // Adapters: start what the project asks for, and turn whatever their reader
            // threads parked into ordinary state. Reader threads never take this lock, so
            // this is the only place their traffic lands.
            rt.tick_adapters();
            scheduled_changed
        };
        // The blocking half, with nothing held. A device that has been unplugged costs its own
        // timeout here and nobody else's. Pump the decisions first, then listen, then immediately
        // pump anything that push fired: leaving a dimmer's new light command on the outbox until
        // the following tick added a whole scheduler interval to every physical automation.
        report_transport(&rt, crate::transport::pump(&rt, &io));
        crate::transport::listen(&rt, &io);
        if rt.lock().outbox_len() > 0 {
            report_transport(&rt, crate::transport::pump(&rt, &io));
        }

        // A driver changed the project — see `Runtime::project_dirty`. Taken rather than read,
        // so a change arriving while this writes is not lost with the flag it set.
        if std::mem::take(&mut rt.lock().project_dirty)
            && let Some(store) = store.as_ref()
        {
            let project = rt.lock().project.clone();
            if let Err(error) = store.lock().save_project(&project) {
                tracing::error!("could not save what a driver reported: {error:#}");
            }
        }

        if scheduled_changed && let Some(store) = store.as_ref() {
            let guard = rt.lock();
            let scheduled = guard.durable_scheduled_actions().to_vec();
            let tasks = guard.durable_scheduled_tasks().to_vec();
            drop(guard);
            let store = store.lock();
            if let Err(error) = store.save_scheduled_actions(&scheduled) {
                tracing::error!("scheduled actions: could not save completed queue: {error:#}");
            }
            if let Err(error) = store.save_scheduled_tasks(&tasks) {
                tracing::error!("scheduled tasks: could not save completed queue: {error:#}");
            }
        }

        // Locks released before touching the disk: writing history must never be the reason a
        // light takes a moment to come on.
        housekeeping.run(&rt, store.as_ref());
    }
}

/// Apply frames from adapters that natively stream updates, without making the synchronous core
/// or the adapter ABI asynchronous. A boolean plus condvar is sufficient: state is held in the
/// runtime inbox, and coalescing wakeups means a busy mesh makes one prompt lock acquisition that
/// drains every queued frame rather than one wake per packet.
fn adapter_event_loop(rt: Arc<Mutex<Runtime>>, wake: Arc<(Mutex<bool>, parking_lot::Condvar)>) {
    let (pending, ready) = &*wake;
    loop {
        let mut pending = pending.lock();
        while !*pending {
            ready.wait(&mut pending);
        }
        *pending = false;
        drop(pending);

        // `tick_adapters` owns the only safe path from an adapter's `Up` frame to runtime state.
        // It also performs normal lifecycle supervision, which is harmless here and keeps a
        // process restart and the first pushed status frame in the same ordering as the tick.
        rt.lock().tick_adapters();
    }
}

/// The background thread's slow half: writing history, pruning it, and looking for habits.
///
/// Kept apart from the fast event loop because these run on their own much longer clocks, and
/// because every one of them touches a disk. A miss costs nothing — the next tick picks it up.
#[derive(Default)]
struct Housekeeping {
    last_prune: Option<std::time::Instant>,
    last_mine: Option<std::time::Instant>,
    last_apps: Option<std::time::Instant>,
    last_scratch: Option<std::time::Instant>,
    last_access: Option<std::time::Instant>,
}

impl Housekeeping {
    /// How long history is kept. `JUNO_HISTORY_DAYS` overrides it.
    ///
    /// A window rather than forever, and a visible one: this table knows when the house wakes up
    /// and when the bedroom light goes off, which makes a retention setting the honest answer
    /// rather than a nicety.
    fn retention_days() -> i64 {
        std::env::var("JUNO_HISTORY_DAYS")
            .ok()
            .and_then(|v| v.trim().parse().ok())
            .filter(|d| *d > 0)
            .unwrap_or(90)
    }

    /// Pick up corrections to the app catalog: once at start, once a day after.
    ///
    /// On its own thread, and that is the whole reason this is not three lines inline. Everything
    /// else here is local work with the locks released; a fetch is a socket to the internet, and
    /// a controller whose broadband is down would otherwise spend that connection's whole timeout
    /// inside the housekeeping loop — which is the loop that pumps the wire, so a wall switch
    /// would go dead for as long as it took DNS to give up. Ahead of the store guard because a
    /// controller with no store still has rooms and screens.
    ///
    /// The stamp is taken before the thread starts rather than after it finishes, so a fetch that
    /// hangs cannot cause a second one to be launched beside it every tick.
    ///
    /// A failure is silent by design. Not being able to reach the internet is the ordinary state
    /// of plenty of controllers, and the copy compiled in is a perfectly good answer — logging a
    /// warning a day about it would only teach people to ignore the log.
    fn refresh_app_catalog(&mut self, rt: &Arc<Mutex<Runtime>>) {
        let due = self
            .last_apps
            .is_none_or(|t| t.elapsed() > std::time::Duration::from_secs(24 * 3600));
        if !due {
            return;
        }
        self.last_apps = Some(std::time::Instant::now());

        let rt = Arc::clone(rt);
        std::thread::spawn(move || {
            if let Ok(catalog) = crate::house::apps::Catalog::fetch() {
                let n = catalog.len();
                rt.lock().set_app_catalog(catalog);
                tracing::info!("apps: catalog refreshed, {n} services");
            }
        });
    }

    /// Expire temporary credentials and keep retrying removals that an offline panel refused.
    ///
    /// Rotations are confirmed from the People page: the newly generated value is shown exactly
    /// once there, so background work cannot leave every person's app holding a code nobody can
    /// retrieve. Temporary expiry is different — delaying removal extends access past policy.
    fn expire_access(
        &mut self,
        rt: &Arc<Mutex<Runtime>>,
        store: &Arc<Mutex<crate::house::store::Store>>,
    ) {
        if self
            .last_access
            .is_some_and(|last| last.elapsed() < std::time::Duration::from_secs(30))
        {
            return;
        }
        self.last_access = Some(std::time::Instant::now());
        let wall = crate::house::automation::unix_now();
        let codes = match store.lock().access_codes() {
            Ok(codes) => codes,
            Err(error) => {
                tracing::error!("access codes: could not read policies: {error:#}");
                return;
            }
        };
        for code in codes {
            let expired =
                code.kind == "temporary" && code.valid_until > 0 && code.valid_until <= wall;
            let assignments = store
                .lock()
                .access_code_assignments_for(code.id)
                .unwrap_or_default();
            for assignment in assignments {
                // Active assignments wait for their policy. Withdrawn assignments are retried
                // here until their panel accepts the removal.
                if assignment.desired && !expired {
                    continue;
                }
                let panel_missing = !panel_exists(&rt.lock(), assignment.panel);
                if assignment.status == "unsupported" || panel_missing {
                    let _ = store
                        .lock()
                        .forget_access_code_assignment(code.id, assignment.panel);
                    continue;
                }
                if assignment.desired {
                    let _ = store
                        .lock()
                        .desire_access_code(code.id, assignment.panel, false);
                }
                let _ = reconcile_access_assignment(rt, store, code.id, assignment.panel, false);
            }
        }
    }

    fn run(
        &mut self,
        rt: &Arc<Mutex<Runtime>>,
        store: Option<&Arc<Mutex<crate::house::store::Store>>>,
    ) {
        self.refresh_app_catalog(rt);

        let Some(store) = store else {
            // Nothing to write to. Drop what has accumulated rather than growing a queue for a
            // reader that does not exist.
            rt.lock().take_journal();
            return;
        };

        self.expire_access(rt, store);

        // History first, and every tick: this is the feed everything else here reads.
        let entries = {
            let mut rt = rt.lock();
            rt.take_journal()
        };
        if !entries.is_empty()
            && let Err(e) = store.lock().record(&entries)
        {
            tracing::error!("history: {e:#}");
        }

        let now = std::time::Instant::now();
        let elapsed = |last: Option<std::time::Instant>| {
            last.map(|t| now.duration_since(t))
                .unwrap_or(std::time::Duration::MAX)
        };

        if elapsed(self.last_prune) > std::time::Duration::from_secs(6 * 3600) {
            self.last_prune = Some(now);
            let store = store.lock();
            let cutoff = crate::house::automation::unix_now() - Self::retention_days() * 86_400;
            match store.prune_before(cutoff) {
                Ok(0) => {}
                Ok(n) => tracing::debug!("history: pruned {n} event(s) past the retention window"),
                Err(e) => tracing::error!("history: could not prune: {e:#}"),
            }
            // The same window, deliberately. What was *asked for* is at least as personal as what
            // changed — more, since it is the sentence — so it must not outlive it.
            match store.prune_intents_before(cutoff) {
                Ok(0) => {}
                Ok(n) => {
                    tracing::debug!("history: pruned {n} request(s) past the retention window")
                }
                Err(e) => tracing::error!("history: could not prune requests: {e:#}"),
            }
            match store.prune_resolutions_before(cutoff) {
                Ok(0) => {}
                Ok(n) => tracing::debug!(
                    "history: pruned {n} learned-resolution record(s) past the retention window"
                ),
                Err(e) => tracing::error!("history: could not prune learned resolutions: {e:#}"),
            }
            match store.prune_automation_audit_before(cutoff) {
                Ok(0) => {}
                Ok(n) => tracing::debug!(
                    "history: pruned {n} automation audit record(s) past the retention window"
                ),
                Err(e) => tracing::error!("history: could not prune automation audit: {e:#}"),
            }
        }

        // What the devices themselves said, rather than what a person asked for.
        //
        // Everything else written here comes from a request, and a request saves before it
        // answers. A driver's scratch does not: a session key, a pairing token and a sequence
        // number are set when a *reply* arrives, on the pump above, with nothing to answer and
        // nobody to save. So a controller that handshook at start-up and was restarted before
        // anybody pressed anything came back having forgotten it.
        //
        // Five seconds because that is the window of work at risk if the power goes, and
        // because only what changed is written — see `Runtime::save_scratch`. On a quiet house
        // this is a hash per device and no disk at all.
        if elapsed(self.last_scratch) > std::time::Duration::from_secs(5) {
            self.last_scratch = Some(now);
            let (mut rt, store) = (rt.lock(), store.lock());
            if let Err(e) = rt.save_scratch(&store) {
                tracing::error!("could not save what a device answered: {e:#}");
            }
        }

        if elapsed(self.last_mine) > std::time::Duration::from_secs(3600) {
            self.last_mine = Some(now);
            // This holds the runtime lock for the whole mine, and that is a considered
            // choice rather than an oversight: measured at roughly 30 ms over a month of
            // history at demo-house scale — see `tests/mine_timing.rs`, which bounds it.
            //
            // It is the one place control-plane work runs against live state, and it gets
            // away with it because it is hourly and small. If that bound is ever tripped the
            // answer is to mine against a detached copy of the project and rules rather than
            // to raise the number, because every room feels this at the same moment.
            //
            // (An earlier comment here claimed it already took a snapshot. It never did.)
            let rt = rt.lock();
            let store = store.lock();
            match crate::house::insight::mine_and_save(
                &rt,
                &store,
                crate::house::automation::unix_now(),
            ) {
                Ok(pending) if !pending.is_empty() => {
                    tracing::info!("insight: {} suggestion(s) waiting", pending.len());
                }
                Ok(_) => {}
                Err(e) => tracing::error!("insight: {e:#}"),
            }
        }
    }
}

// ---------------------------------------------------------------------------------------
// Rendered answers
// ---------------------------------------------------------------------------------------

/// How stale a cached render may get before it is rebuilt regardless.
///
/// The backstop, not the mechanism: a render is normally dropped the moment the house changes.
/// This exists because [`Runtime::revision`] is bumped where changes funnel rather than at
/// every possible site, so a change nobody thought to announce shows up within a fraction of a
/// second instead of never. Well inside "synchronised, but it need not be instant".
const RENDER_MAX_AGE: std::time::Duration = std::time::Duration::from_millis(200);

/// The big read-only answers, rendered once per change rather than once per asker.
///
/// `/project` is 3.6 ms of JSON on a thirteen-device house and grows with it. Twenty panels
/// polling it once a second spent 73 ms of every second re-deriving an identical answer while
/// holding the runtime lock. Rendering is a pure function of the house — control-plane work
/// that had ended up on the data plane, which is the shape §0 exists to catch.
///
/// The point is not that a render is faster. It is that the cost stops scaling with the number
/// of people looking: one panel and forty panels now cost the house the same.
#[derive(Default)]
pub(crate) struct Renders {
    project: Option<Rendered>,
    snapshot: Option<Rendered>,
}

struct Rendered {
    body: Arc<str>,
    revision: u64,
    at: std::time::Instant,
}

impl Rendered {
    fn still_good(&self, revision: u64) -> bool {
        self.revision == revision && self.at.elapsed() < RENDER_MAX_AGE
    }
}

/// Render `what` if the house has moved since last time, and hand out the answer either way.
///
/// The runtime lock is taken to read the revision and, only when it is stale, to render. It is
/// never held while the answer is written to a socket.
fn rendered(
    cache: &Mutex<Renders>,
    rt: &Arc<Mutex<Runtime>>,
    which: Which,
    build: impl FnOnce(&Runtime) -> Value,
) -> Arc<str> {
    let revision = rt.lock().revision();
    {
        let cache = cache.lock();
        let slot = match which {
            Which::Project => &cache.project,
            Which::Snapshot => &cache.snapshot,
        };
        if let Some(hit) = slot
            && hit.still_good(revision)
        {
            return Arc::clone(&hit.body);
        }
    }

    // Rendered under the lock because it reads the whole house; the lock is released before
    // this goes anywhere near a client.
    let body: Arc<str> = {
        let rt = rt.lock();
        Arc::from(build(&rt).to_string().as_str())
    };
    let fresh = Rendered {
        body: Arc::clone(&body),
        revision,
        at: std::time::Instant::now(),
    };
    let mut cache = cache.lock();
    match which {
        Which::Project => cache.project = Some(fresh),
        Which::Snapshot => cache.snapshot = Some(fresh),
    }
    body
}

#[derive(Clone, Copy)]
enum Which {
    Project,
    Snapshot,
}

// ---------------------------------------------------------------------------------------
// Telling a screen that something happened
// ---------------------------------------------------------------------------------------

/// `GET /events` — server-sent events, one line per change.
///
/// **What it deliberately does not send is the change itself.** It sends the revision, and the
/// screen re-reads whatever view it draws. That costs almost nothing now that a view is
/// rendered once per change rather than once per asker, and it means a client cannot drift:
/// there is no incremental state to apply wrongly, no ordering to get wrong, and a client that
/// misses an event catches up on the next one. Diffs can come later if a payload ever gets big
/// enough to be worth the bugs.
///
/// SSE rather than a websocket because the traffic is one-directional — commands already have
/// a perfectly good POST — and because it reconnects by itself.
///
/// A [`tokio::sync::watch`] channel carries the latest committed revision. It is deliberately a
/// level rather than a queue: a slow browser need only fetch the latest project, never replay a
/// stale sequence of sensor readings. Unlike the old periodic revision check, waiting here does
/// no work at all until the runtime receives and commits an event from a device stream.
async fn events_route(
    axum::extract::State(app): axum::extract::State<App>,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    // Told immediately what the house is at, so a screen that has just connected does not have
    // to wait for something to happen before it knows it is current.
    let mut revisions = app.revisions.subscribe();
    // Subscribe before reading so a report committed during connection setup cannot land in the
    // gap between a runtime read and waiting for the next signal.
    let mut sent = *revisions.borrow_and_update();

    let stream = async_stream::stream! {
        // `retry` tells the browser how soon to come back if this drops. Two seconds because
        // a controller restart should have a screen current again before somebody has walked
        // to it, and the default is a guess made by whoever wrote the browser.
        yield Ok::<_, std::convert::Infallible>(
            axum::response::sse::Event::default()
                .retry(std::time::Duration::from_secs(2))
                .data(json!({ "revision": sent }).to_string()),
        );
        loop {
            // Sleeps until the runtime commits a real state, notification, inventory, or
            // configuration change. In particular, a Zigbee AP's pushed report wakes the page
            // directly; there is no timer on this connection and no browser-side polling loop.
            if revisions.changed().await.is_err() {
                break;
            }
            let now = *revisions.borrow_and_update();
            if now == sent {
                continue;
            }
            sent = now;
            yield Ok(axum::response::sse::Event::default()
                .data(json!({ "revision": now }).to_string()));
        }
    };

    cors(axum::response::Sse::new(stream).into_response())
}

/// One screen's live control channel: what it is being told to do, as it happens.
///
/// Deliberately a second stream rather than more traffic on `/events`. That one is the house's
/// state, and it coalesces by design — it says "something changed, read again", which is right
/// for a light's level and wrong for a d-pad, where two presses in a tick are two presses and a
/// re-read would move the cursor once. So this carries each frame through in order and holds no
/// state at all: a screen that reconnects has missed what happened while it was away, which is
/// the correct answer for input.
///
/// Scoped to one device, because a house with a screen in every room should not have each of
/// them reading everybody else's presses.
async fn control_route(
    axum::extract::State(app): axum::extract::State<App>,
    axum::extract::Query(q): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    let device: Option<u32> = q.get("device").and_then(|d| d.parse().ok());
    // Which of that device's channels. Absent means all of them, which is what a diagnostic
    // wants and never what a real subscriber does — a page cannot act on a CEC message and the
    // CEC service cannot move a cursor.
    let channel = q.get("channel").cloned();
    let mut frames = app.rt.lock().control_stream();

    let stream = async_stream::stream! {
        yield Ok::<_, std::convert::Infallible>(
            axum::response::sse::Event::default()
                .retry(std::time::Duration::from_secs(2))
                .comment("control"),
        );
        loop {
            match frames.recv().await {
                Ok(frame) => {
                    // A screen asks for its own device. Anything else on the bus is another
                    // room's and is none of its business.
                    if let Some(want) = device
                        && frame.get("device").and_then(Value::as_u64) != Some(u64::from(want))
                    {
                        continue;
                    }
                    if let Some(want) = &channel
                        && frame.get("channel").and_then(Value::as_str) != Some(want.as_str())
                    {
                        continue;
                    }
                    let payload = frame.get("payload").cloned().unwrap_or(Value::Null);
                    yield Ok(axum::response::sse::Event::default().data(payload.to_string()));
                }
                // Fell behind. Skipping to the present is right for input: the presses it
                // missed are stale, and replaying them would move a cursor somebody has since
                // moved themselves.
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    };

    cors(axum::response::Sse::new(stream).into_response())
}

/// Run a turn of a setup conversation as a job, and answer with what to watch.
///
/// The answer is `{ job }`, not `{ session }`: a turn takes as long as somebody takes to walk
/// over and press a button, and a request that waited for that is a spinner. Whoever asked
/// watches `/events` and reads the job, whose `detail` carries the session once the flow needs
/// them again — which is the same feedback shape a Crestron module gives with Busy and
/// Success, and the same one a Control4 authorise action gives.
///
/// Keyed on the driver and the session, so a second press of the button joins the turn already
/// running instead of starting a rival conversation with the same bridge.
fn setup_job(
    rt: &Arc<Mutex<Runtime>>,
    survey: &Arc<Mutex<crate::discovery::survey::SurveyCache>>,
    jobs: &Arc<job::Jobs>,
    driver_id: &str,
    session: Option<u32>,
    turn: impl FnOnce(
        &Arc<Mutex<Runtime>>,
        &dyn Fn(&str),
        &dyn Fn() -> bool,
    ) -> Result<crate::discovery::Session, String>
    + Send
    + 'static,
) -> Value {
    let about = match session {
        Some(id) => format!("{driver_id}#{id}"),
        None => driver_id.to_string(),
    };
    let house = Arc::clone(rt);
    let survey = Arc::clone(survey);
    let started = jobs.start(rt, "setup", &about, move |progress| {
        progress.note("talking to the device");
        let session = turn(&house, &|note| progress.note(note), &|| {
            progress.cancelled()
        })?;
        if let crate::driver::host::SetupStep::Done { devices, .. } = &session.step {
            survey.lock().learn_names(devices);
        }
        serde_json::to_value(session).map_err(|e| e.to_string())
    });
    json!({ "ok": true, "job": started })
}

fn benchmark_case(value: &Value) -> Result<Value, String> {
    let Some(object) = value.as_object() else {
        return Err("every benchmark case must be an object".into());
    };
    let id = object
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim();
    if id.is_empty() || id.chars().count() > 200 {
        return Err("every benchmark case needs an id of at most 200 characters".into());
    }
    let prompts = object.get("prompts").and_then(Value::as_array);
    if !prompts.is_some_and(|turns| {
        !turns.is_empty()
            && turns.len() <= 20
            && turns
                .iter()
                .all(|turn| turn.as_str().is_some_and(|text| !text.trim().is_empty()))
    }) {
        return Err(format!("benchmark {id} needs 1 to 20 non-empty user turns"));
    }
    if !object
        .get("expected")
        .and_then(Value::as_array)
        .is_some_and(|expected| !expected.is_empty() && expected.len() <= 30)
    {
        return Err(format!("benchmark {id} needs 1 to 30 expected conditions"));
    }
    let Some(benchmark) = object.get("benchmark").and_then(Value::as_object) else {
        return Err(format!("benchmark {id} has no benchmark definition"));
    };
    if benchmark.get("status").and_then(Value::as_str) != Some("saved") {
        return Err(format!("benchmark {id} is still a draft"));
    }
    if benchmark.get("approved_by").and_then(Value::as_str) != Some("human")
        || !benchmark
            .get("approved_at")
            .and_then(Value::as_str)
            .is_some_and(|value| !value.trim().is_empty())
        || !benchmark
            .get("approved_run_at")
            .and_then(Value::as_str)
            .is_some_and(|value| !value.trim().is_empty())
    {
        return Err(format!(
            "benchmark {id} needs explicit human approval of a completed run"
        ));
    }
    if !benchmark
        .get("revision")
        .and_then(Value::as_u64)
        .is_some_and(|revision| revision > 0)
    {
        return Err(format!("benchmark {id} needs a positive revision"));
    }
    if !benchmark
        .get("expected_result")
        .and_then(Value::as_str)
        .is_some_and(|expected| !expected.trim().is_empty() && expected.chars().count() <= 4_000)
    {
        return Err(format!(
            "benchmark {id} needs a human-authored expected result"
        ));
    }
    if !matches!(
        benchmark.get("setup_mode").and_then(Value::as_str),
        Some("auditor" | "manual")
    ) {
        return Err(format!("benchmark {id} has an invalid starting-state mode"));
    }
    let mut clean = object.clone();
    clean.remove("result");
    clean.remove("verdict");
    Ok(Value::Object(clean))
}

const AI_SYSTEM_CONFIG_KEY: &str = "ai_system_config_v1";

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
struct StoredAiSystemConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    room_template: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    house_template: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    tools: Vec<StoredAiToolOverride>,
    #[serde(default)]
    updated_at: i64,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct StoredAiToolOverride {
    name: String,
    enabled: bool,
    description: String,
    parameters: Value,
}

#[derive(Debug, serde::Deserialize)]
struct AiSystemSave {
    #[serde(default)]
    scope: String,
    #[serde(default)]
    template: String,
    #[serde(default)]
    tools: Vec<StoredAiToolOverride>,
    #[serde(default)]
    reset_all: bool,
}

fn read_ai_system_config(
    store: Option<&Arc<Mutex<crate::house::store::Store>>>,
) -> Result<StoredAiSystemConfig, String> {
    let Some(store) = store else {
        return Ok(StoredAiSystemConfig::default());
    };
    let raw = store
        .lock()
        .meta(AI_SYSTEM_CONFIG_KEY)
        .map_err(|error| format!("could not read AI configuration: {error}"))?;
    raw.as_deref()
        .map(serde_json::from_str)
        .transpose()
        .map_err(|error| format!("stored AI configuration is invalid: {error}"))
        .map(|config| config.unwrap_or_default())
}

fn default_tool_documents() -> Vec<Value> {
    ai::tools().as_array().cloned().unwrap_or_default()
}

fn tool_name(tool: &Value) -> &str {
    tool.get("function")
        .and_then(|function| function.get("name"))
        .and_then(Value::as_str)
        .unwrap_or_default()
}

fn effective_tools(config: &StoredAiSystemConfig) -> Value {
    let overrides = config
        .tools
        .iter()
        .map(|tool| (tool.name.as_str(), tool))
        .collect::<std::collections::BTreeMap<_, _>>();
    Value::Array(
        default_tool_documents()
            .into_iter()
            .filter_map(|mut tool| {
                if let Some(configured) = overrides.get(tool_name(&tool)) {
                    if !configured.enabled {
                        return None;
                    }
                    if let Some(function) = tool.get_mut("function").and_then(Value::as_object_mut)
                    {
                        function.insert("description".into(), json!(&configured.description));
                        function.insert("parameters".into(), configured.parameters.clone());
                    }
                }
                Some(tool)
            })
            .collect(),
    )
}

fn tool_editor_documents(config: &StoredAiSystemConfig) -> Vec<Value> {
    let overrides = config
        .tools
        .iter()
        .map(|tool| (tool.name.as_str(), tool))
        .collect::<std::collections::BTreeMap<_, _>>();
    default_tool_documents()
        .into_iter()
        .map(|tool| {
            let name = tool_name(&tool);
            let function = tool.get("function").and_then(Value::as_object);
            let default_description = function
                .and_then(|value| value.get("description"))
                .cloned()
                .unwrap_or_else(|| json!(""));
            let default_parameters = function
                .and_then(|value| value.get("parameters"))
                .cloned()
                .unwrap_or_else(|| json!({ "type": "object" }));
            let configured = overrides.get(name).copied();
            let enabled = configured.map(|value| value.enabled).unwrap_or(true);
            let description = configured
                .map(|value| json!(&value.description))
                .unwrap_or_else(|| default_description.clone());
            let parameters = configured
                .map(|value| value.parameters.clone())
                .unwrap_or_else(|| default_parameters.clone());
            json!({
                "name": name,
                "mode": tool.get("x-juno-mode").and_then(Value::as_str).unwrap_or("write"),
                "enabled": enabled,
                "description": description,
                "parameters": parameters,
                "default_description": default_description,
                "default_parameters": default_parameters,
                "customized": !enabled || configured.is_some_and(|value| {
                    json!(&value.description) != default_description || value.parameters != default_parameters
                }),
            })
        })
        .collect()
}

fn configured_prompt(
    rt: &Runtime,
    config: &StoredAiSystemConfig,
    current_room: Option<crate::house::project::RoomId>,
    daypart: Option<ai::Daypart>,
    person: Option<&str>,
    said: Option<&str>,
    whole_house: bool,
) -> Result<String, String> {
    let default = ai::prompt_template(whole_house);
    let template = if whole_house {
        config.house_template.as_deref()
    } else {
        config.room_template.as_deref()
    }
    .unwrap_or(&default);
    let fields =
        ai::prompt_template_fields_for(rt, current_room, daypart, person, said, whole_house);
    ai::render_prompt_template(template, &fields)
}

fn ai_system_document(
    rt: &Runtime,
    config: &StoredAiSystemConfig,
    current_room: Option<crate::house::project::RoomId>,
    daypart: Option<ai::Daypart>,
    person: Option<&str>,
    whole_house: bool,
) -> Value {
    let default_template = ai::prompt_template(whole_house);
    let template = if whole_house {
        config.house_template.as_deref()
    } else {
        config.room_template.as_deref()
    }
    .unwrap_or(&default_template);
    let fields = ai::prompt_template_fields(rt, current_room, daypart, person, whole_house);
    match ai::render_prompt_template(template, &fields) {
        Ok(active_prompt) => json!({
            "scope": if whole_house { "house" } else { "room" },
            "template": template,
            "default_template": default_template,
            "customized": template != default_template,
            "active_prompt": active_prompt,
            "fields": fields,
            "tools": tool_editor_documents(config),
            "updated_at": config.updated_at,
        }),
        Err(error) => json!({ "error": error }),
    }
}

fn validate_tool_parameters(name: &str, parameters: &Value) -> Result<(), String> {
    let Some(schema) = parameters.as_object() else {
        return Err(format!("tool `{name}` parameters must be a JSON object"));
    };
    if schema.get("type").and_then(Value::as_str) != Some("object") {
        return Err(format!(
            "tool `{name}` parameter schema must declare `type` as `object`"
        ));
    }
    if schema
        .get("properties")
        .is_some_and(|properties| !properties.is_object())
    {
        return Err(format!(
            "tool `{name}` parameter schema `properties` must be an object"
        ));
    }
    if schema.get("required").is_some_and(|required| {
        !required
            .as_array()
            .is_some_and(|fields| fields.iter().all(Value::is_string))
    }) {
        return Err(format!(
            "tool `{name}` parameter schema `required` must be an array of field names"
        ));
    }
    Ok(())
}

fn normalized_ai_system_config(
    rt: &Runtime,
    mut current: StoredAiSystemConfig,
    request: AiSystemSave,
) -> Result<StoredAiSystemConfig, String> {
    if request.reset_all {
        return Ok(StoredAiSystemConfig {
            updated_at: crate::house::automation::unix_now(),
            ..Default::default()
        });
    }
    let whole_house = match request.scope.as_str() {
        "room" => false,
        "house" => true,
        _ => return Err("scope must be `room` or `house`".into()),
    };
    let fields = ai::prompt_template_fields(
        rt,
        rt.project.rooms.first().map(|room| room.id),
        None,
        None,
        whole_house,
    );
    ai::render_prompt_template(&request.template, &fields)?;
    let default_template = ai::prompt_template(whole_house);
    let stored_template = (request.template != default_template).then_some(request.template);
    if whole_house {
        current.house_template = stored_template;
    } else {
        current.room_template = stored_template;
    }

    let defaults = default_tool_documents();
    let default_names = defaults
        .iter()
        .map(tool_name)
        .collect::<std::collections::BTreeSet<_>>();
    let incoming_names = request
        .tools
        .iter()
        .map(|tool| tool.name.as_str())
        .collect::<std::collections::BTreeSet<_>>();
    if incoming_names.len() != request.tools.len() || incoming_names != default_names {
        return Err("tools must contain every built-in tool exactly once".into());
    }
    let mut overrides = Vec::new();
    for tool in request.tools {
        if tool.description.chars().count() > 8_000 {
            return Err(format!("tool `{}` description is too long", tool.name));
        }
        validate_tool_parameters(&tool.name, &tool.parameters)?;
        let default = defaults
            .iter()
            .find(|candidate| tool_name(candidate) == tool.name)
            .expect("the name set was checked");
        let function = default["function"]
            .as_object()
            .expect("Core tools have functions");
        let default_description = function["description"].as_str().unwrap_or_default();
        let default_parameters = &function["parameters"];
        if !tool.enabled
            || tool.description != default_description
            || &tool.parameters != default_parameters
        {
            overrides.push(tool);
        }
    }
    current.tools = overrides;
    current.updated_at = crate::house::automation::unix_now();
    Ok(current)
}

/// Rooms named by id or by what people call them, in one place.
///
/// Both, because both callers are real: a screen holds ids and an assistant holds the word
/// somebody said out loud. A single value is accepted as well as a list — "play this in the
/// kitchen" is the common case and should not have to be written as a list of one.
fn resolve_rooms(
    rt: &Runtime,
    value: Option<&Value>,
) -> Result<Vec<crate::house::project::RoomId>, String> {
    let items: Vec<&Value> = match value {
        None => return Err("rooms is required".into()),
        Some(Value::Array(list)) => list.iter().collect(),
        Some(one) => vec![one],
    };
    let mut rooms = Vec::new();
    for item in items {
        let id = match item {
            Value::Number(n) => n.as_u64().map(|n| n as u32),
            Value::String(name) => ai::resolve_room(&rt.project, name).ok(),
            _ => None,
        }
        .ok_or_else(|| format!("no room matching {item}"))?;
        if rt.project.room(id).is_none() {
            return Err(format!("no room {id}"));
        }
        if !rooms.contains(&id) {
            rooms.push(id);
        }
    }
    if rooms.is_empty() {
        return Err("rooms is empty".into());
    }
    Ok(rooms)
}

/// The adopted voice endpoint the switch calls `name`.
///
/// Matched on the `Device` property rather than on a device or binding name, because those are
/// whatever an installer typed and this is what the endpoint says in its hello. Two speakers
/// behind one NAT share an address and cannot be told apart any other way.
fn voice_endpoint(rt: &Runtime, name: &str) -> Option<crate::house::project::BindingId> {
    let name = name.trim();
    if name.is_empty() {
        return None;
    }
    rt.project
        .bindings
        .iter()
        .filter(|b| b.proxy_type == "voice_speaker")
        .find(|b| {
            rt.project
                .resolved_properties(b.device)
                .into_iter()
                .any(|(key, value)| key == "Device" && value.as_str() == Some(name))
        })
        .map(|b| b.id)
}

/// Security controllers that can receive a household access credential.
///
/// The panel is the transport-owning parent of a dynamic partition, or the partition device
/// itself for a one-piece driver. Detection stays on proxy semantics; Core never needs a list of
/// alarm manufacturers. Programming is separately capability-checked through driver actions.
fn access_code_panels(rt: &Runtime) -> Vec<Value> {
    let mut ids = std::collections::BTreeSet::new();
    // An offline panel may not have presented its partitions since this boot. Its manifest still
    // proves what it is, so desired assignments do not depend on the alarm being online first.
    for device in rt
        .project
        .devices
        .iter()
        .filter(|device| device.parent.is_none())
    {
        let carries_security = rt
            .manifest_of(device.id)
            .and_then(|manifest| manifest.children.as_ref())
            .is_some_and(|children| {
                children
                    .proxies
                    .iter()
                    .any(|proxy| proxy == "security_partition")
            });
        if carries_security {
            ids.insert(device.id);
        }
    }
    for binding in rt
        .project
        .bindings
        .iter()
        .filter(|binding| binding.proxy_type == "security_partition")
    {
        let panel = rt
            .project
            .device(binding.device)
            .and_then(|device| device.parent)
            .unwrap_or(binding.device);
        ids.insert(panel);
    }

    ids.into_iter()
        .filter_map(|id| {
            let device = rt.project.device(id)?;
            let actions = rt.actions_for(id);
            let can_set = actions.iter().any(|action| action.name == "set_access_code");
            let can_remove = actions
                .iter()
                .any(|action| action.name == "remove_access_code");
            Some(json!({
                "id": id,
                "name": device.name,
                "driver_id": device.driver_id,
                "can_program": can_set && can_remove,
                "detail": if can_set && can_remove {
                    "This driver accepts code provisioning requests."
                } else {
                    "This driver can use a code but does not expose panel user programming. The assignment stays in Juno until the driver gains that capability."
                },
            }))
        })
        .collect()
}

fn panel_exists(rt: &Runtime, panel: u32) -> bool {
    access_code_panels(rt)
        .iter()
        .any(|candidate| candidate.get("id").and_then(Value::as_u64) == Some(panel as u64))
}

/// Project one desired credential assignment through the driver's optional programming door.
///
/// `Ok(true)` means a removal was dispatched and the desired-state row can go away. A set stays
/// visible as `sent`: driver actions queue work on persistent transports but cannot claim the
/// panel committed it until a future driver reports that fact back.
fn dispatch_access_code(
    rt: &mut Runtime,
    material: &crate::house::store::AccessCodeMaterial,
    panel: u32,
    desired: bool,
) -> Result<bool, String> {
    let action = if desired {
        "set_access_code"
    } else {
        "remove_access_code"
    };
    if !rt
        .actions_for(panel)
        .iter()
        .any(|declared| declared.name == action)
    {
        return Err("unsupported: this panel driver does not expose user-code programming".into());
    }

    let mut args = crate::driver::Args::new();
    args.insert("access_code_id".into(), json!(material.access.id));
    args.insert("person_id".into(), json!(material.access.person));
    args.insert("label".into(), json!(material.access.label));
    // Sent only to the driver action. No response body, project document, or log receives it.
    args.insert("code".into(), json!(material.code));
    args.insert("kind".into(), json!(material.access.kind));
    args.insert("valid_from".into(), json!(material.access.valid_from));
    args.insert("valid_until".into(), json!(material.access.valid_until));
    let mut events = Vec::new();
    rt.action(panel, action, &args, &mut events)
        .map_err(|error| error.to_string())?;
    Ok(!desired)
}

fn reconcile_access_assignment(
    rt: &Arc<Mutex<Runtime>>,
    store: &Arc<Mutex<crate::house::store::Store>>,
    code: i64,
    panel: u32,
    desired: bool,
) -> Result<(), String> {
    let material = store
        .lock()
        .access_code_material(code)
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "no such access code".to_string())?;
    let outcome = dispatch_access_code(&mut rt.lock(), &material, panel, desired);
    let held = store.lock();
    match outcome {
        Ok(true) => {
            held.forget_access_code_assignment(code, panel)
                .map_err(|error| error.to_string())?;
        }
        Ok(false) => {
            held.set_access_code_assignment_status(
                code,
                panel,
                "sent",
                "The driver accepted the provisioning request; panel confirmation is not available yet.",
                true,
            )
            .map_err(|error| error.to_string())?;
        }
        Err(detail) if detail.starts_with("unsupported:") => {
            held.set_access_code_assignment_status(
                code,
                panel,
                "unsupported",
                detail.trim_start_matches("unsupported: "),
                false,
            )
            .map_err(|error| error.to_string())?;
        }
        Err(detail) => {
            held.set_access_code_assignment_status(code, panel, "failed", &detail, false)
                .map_err(|error| error.to_string())?;
        }
    }
    Ok(())
}

fn route(
    rt: &Arc<Mutex<Runtime>>,
    survey: &Arc<Mutex<crate::discovery::survey::SurveyCache>>,
    jobs: &Arc<job::Jobs>,
    store: Option<&Arc<Mutex<crate::house::store::Store>>>,
    method: &str,
    path: &str,
    param: &dyn Fn(&str) -> Option<String>,
    body: &[u8],
) -> Value {
    // Identity, people, dealer consent and the network inventory. Answered first and in their
    // own module: none of it is the house, and this function is long enough already. `None`
    // means it was not one of those, so the house gets asked as it always did.
    if let Some(answer) = site::route(store, method, path, param, body) {
        return answer;
    }
    // Drivers followed from GitHub repositories — see `github`.
    if let Some(answer) = github::route(rt, jobs, store, method, path, param, body) {
        return answer;
    }

    // A developer's checkout, asked whether it is behind and told to pull. Not compiled into a
    // controller in a house — see `crate::dev`, which is the only place any of it lives. This
    // is the whole of its contact with the rest of core, and it is deliberately three lines.
    #[cfg(feature = "devtools")]
    if let Some(answer) = crate::dev::route(rt, method, path) {
        return answer;
    }

    match (method, path) {
        ("GET", "/health") => json!({ "ok": true }),

        ("GET", "/access-codes") => {
            let Some(store) = store else {
                return json!({ "error": "access codes need a persistent controller store" });
            };
            let stored = {
                let held = store.lock();
                (held.access_codes(), held.access_code_assignments())
            };
            match stored {
                (Ok(codes), Ok(assignments)) => json!({
                    "codes": codes,
                    "assignments": assignments,
                    "panels": access_code_panels(&rt.lock()),
                    "kinds": crate::site::access::KINDS,
                }),
                (Err(error), _) | (_, Err(error)) => json!({ "error": error.to_string() }),
            }
        }

        ("POST", "/access-codes") => {
            let Some(store) = store else {
                return json!({ "error": "access codes need a persistent controller store" });
            };
            let Ok(request) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let Some(person) = request.get("person").and_then(Value::as_i64) else {
                return json!({ "error": "person is required" });
            };
            let label = request
                .get("label")
                .and_then(Value::as_str)
                .unwrap_or("Access code");
            let code = request.get("code").and_then(Value::as_str).unwrap_or("");
            let digits = request.get("digits").and_then(Value::as_i64).unwrap_or(4);
            let kind = request
                .get("kind")
                .and_then(Value::as_str)
                .unwrap_or("permanent");
            let valid_from = request
                .get("valid_from")
                .and_then(Value::as_i64)
                .unwrap_or(0);
            let valid_until = request
                .get("valid_until")
                .and_then(Value::as_i64)
                .unwrap_or(0);
            let rotation_days = request
                .get("rotation_days")
                .and_then(Value::as_i64)
                .unwrap_or(0);
            match crate::site::access::add(
                &store.lock(),
                person,
                label,
                code,
                digits,
                kind,
                valid_from,
                valid_until,
                rotation_days,
            ) {
                Ok(created) => json!({
                    "ok": true,
                    "access_code": created.access,
                    "generated_code": created.generated,
                }),
                Err(error) => json!({ "error": error.to_string() }),
            }
        }

        ("POST", "/access-codes/rotate") => {
            let Some(store) = store else {
                return json!({ "error": "access codes need a persistent controller store" });
            };
            let Ok(request) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let Some(code) = request.get("code").and_then(Value::as_i64) else {
                return json!({ "error": "code is required" });
            };
            let created = match crate::site::access::rotate(&store.lock(), code) {
                Ok(created) => created,
                Err(error) => return json!({ "error": error.to_string() }),
            };
            let assignments = store
                .lock()
                .access_code_assignments_for(code)
                .unwrap_or_default();
            for assignment in assignments
                .into_iter()
                .filter(|assignment| assignment.desired)
            {
                let _ = reconcile_access_assignment(rt, store, code, assignment.panel, true);
            }
            json!({
                "ok": true,
                "access_code": created.access,
                "generated_code": created.generated,
            })
        }

        ("POST", "/access-codes/assign") => {
            let Some(store) = store else {
                return json!({ "error": "access codes need a persistent controller store" });
            };
            let Ok(request) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let Some(code) = request.get("code").and_then(Value::as_i64) else {
                return json!({ "error": "code is required" });
            };
            let access = store.lock().access_code(code).ok().flatten();
            let Some(access) = access else {
                return json!({ "error": "no such access code" });
            };
            let wanted: std::collections::BTreeSet<u32> = request
                .get("panels")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|panel| panel.as_u64().map(|id| id as u32))
                .collect();
            if !wanted.is_empty()
                && access.kind == "temporary"
                && access.valid_until <= crate::house::automation::unix_now()
            {
                return json!({ "error": "that temporary access code has expired" });
            }
            {
                let held = rt.lock();
                if let Some(missing) = wanted.iter().find(|panel| !panel_exists(&held, **panel)) {
                    return json!({ "error": format!("device {missing} is not a security panel") });
                }
            }
            let existing = store
                .lock()
                .access_code_assignments_for(code)
                .unwrap_or_default();
            let currently: std::collections::BTreeSet<u32> = existing
                .iter()
                .filter(|assignment| assignment.desired)
                .map(|assignment| assignment.panel)
                .collect();

            for panel in wanted.difference(&currently).copied().collect::<Vec<_>>() {
                if let Err(error) = store.lock().desire_access_code(code, panel, true) {
                    return json!({ "error": error.to_string() });
                }
                let _ = reconcile_access_assignment(rt, store, code, panel, true);
            }
            for panel in currently.difference(&wanted).copied().collect::<Vec<_>>() {
                let prior = existing.iter().find(|assignment| assignment.panel == panel);
                // An unsupported assignment was never written to the panel, so withdrawing the
                // desired state can forget it immediately. Anything dispatched is retained until
                // its driver accepts the removal.
                if prior.is_some_and(|assignment| assignment.status == "unsupported") {
                    let _ = store.lock().forget_access_code_assignment(code, panel);
                    continue;
                }
                if let Err(error) = store.lock().desire_access_code(code, panel, false) {
                    return json!({ "error": error.to_string() });
                }
                let _ = reconcile_access_assignment(rt, store, code, panel, false);
            }
            json!({ "ok": true })
        }

        ("POST", "/access-codes/reconcile") => {
            let Some(store) = store else {
                return json!({ "error": "access codes need a persistent controller store" });
            };
            let assignments = match store.lock().access_code_assignments() {
                Ok(assignments) => assignments,
                Err(error) => return json!({ "error": error.to_string() }),
            };
            for assignment in &assignments {
                let _ = reconcile_access_assignment(
                    rt,
                    store,
                    assignment.code,
                    assignment.panel,
                    assignment.desired,
                );
            }
            json!({ "ok": true, "checked": assignments.len() })
        }

        ("POST", "/access-codes/remove") => {
            let Some(store) = store else {
                return json!({ "error": "access codes need a persistent controller store" });
            };
            let Ok(request) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let Some(code) = request.get("code").and_then(Value::as_i64) else {
                return json!({ "error": "code is required" });
            };
            match store.lock().remove_access_code(code) {
                Ok(true) => json!({ "ok": true }),
                Ok(false) => json!({ "error": "no such access code" }),
                Err(error) => json!({ "error": error.to_string() }),
            }
        }

        ("POST", "/geocode/address") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let Some(address) = req.get("address").and_then(Value::as_str) else {
                return json!({ "error": "address must be text" });
            };
            match geocode::census(address) {
                Ok(matches) => json!({
                    "ok": true,
                    "provider": "U.S. Census Geocoder",
                    "matches": matches,
                }),
                Err(error) => json!({ "error": error }),
            }
        }

        // Identity and the handful of whole-house facts shared by both frontends. This is one
        // document because name, timezone and coordinates describe the same installation; a
        // partial POST keeps fields a panel did not edit.
        ("GET", "/house-settings") => {
            let mut answer = house_settings_json(&rt.lock());
            // What this controller is called, beside what the *house* is called. Two different
            // things that a settings page shows together: "Home" is the house, and the name in a
            // picker is the box in the cupboard.
            if let Some(obj) = answer.as_object_mut() {
                obj.insert("controller".into(), json!(controller_name(store)));
            }
            answer
        }

        ("POST", "/house-settings") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let mut rt = rt.lock();
            let mut settings = rt.project.settings.clone();
            let mut position = rt.project.position;

            if let Some(value) = req.get("name") {
                let Some(name) = value.as_str().map(str::trim) else {
                    return json!({ "error": "name must be text" });
                };
                if name.is_empty() || name.chars().count() > 80 {
                    return json!({ "error": "name must be 1 to 80 characters" });
                }
                settings.name = name.to_string();
            }
            if let Some(value) = req.get("description") {
                let Some(description) = value.as_str().map(str::trim) else {
                    return json!({ "error": "description must be text" });
                };
                if description.chars().count() > 2_000 {
                    return json!({ "error": "description must be at most 2000 characters" });
                }
                settings.description = description.to_string();
            }
            if let Some(value) = req.get("address") {
                let Some(address) = value.as_str().map(str::trim) else {
                    return json!({ "error": "address must be text" });
                };
                if address.chars().count() > 200 {
                    return json!({ "error": "address must be at most 200 characters" });
                }
                settings.address = address.to_string();
            }

            // What this controller is called, which is not a house setting and is deliberately
            // handled before them: it lands in the store rather than the project — see
            // `CONTROLLER_NAME` — and it re-announces immediately, because a name nobody can see
            // until the controller is restarted is a name somebody will assume did not save.
            if let Some(value) = req.get("controller") {
                let Some(name) = value.as_str().map(str::trim) else {
                    return json!({ "error": "controller must be text" });
                };
                if name.chars().count() > 63 {
                    return json!({
                        "error": "a controller name is at most 63 characters — it is a Bonjour \
                                  instance label, and a longer one cannot be announced",
                    });
                }
                let Some(store) = store else {
                    return json!({
                        "error": "this controller is running without a store, so there is nowhere \
                                  to keep its name",
                    });
                };
                // Empty means "go back to the machine's own name" rather than "call it nothing":
                // an unnamed controller in a picker is a row nobody can identify.
                let name = if name.is_empty() {
                    crate::discovery::default_controller_name()
                } else {
                    name.to_string()
                };
                if let Err(error) = store.lock().set_meta(CONTROLLER_NAME, &name) {
                    return json!({ "error": format!("could not save the name: {error}") });
                }
                crate::discovery::reannounce(&name);
                return json!({ "ok": true, "controller": name });
            }

            // The home screen's arrangement. `null` clears it back to "nobody has arranged this",
            // which is a different state from an empty list — see `HouseSettings::dashboard`.
            match req.get("dashboard") {
                None => {}
                Some(Value::Null) => settings.dashboard = None,
                Some(Value::Array(tiles)) => {
                    if tiles.len() > 200 {
                        return json!({ "error": "a home screen may hold at most 200 tiles" });
                    }
                    let mut clean = Vec::with_capacity(tiles.len());
                    for tile in tiles {
                        let Some(id) = tile.as_str().map(str::trim).filter(|id| !id.is_empty())
                        else {
                            return json!({ "error": "every dashboard tile must be a non-empty id" });
                        };
                        if id.chars().count() > 120 {
                            return json!({ "error": "a dashboard tile id is at most 120 characters" });
                        }
                        // Deduplicated here rather than where it is drawn: the same tile twice is
                        // two tiles that move together, and every screen would have to notice.
                        if !clean.iter().any(|seen: &String| seen == id) {
                            clean.push(id.to_string());
                        }
                    }
                    settings.dashboard = Some(clean);
                }
                Some(_) => {
                    return json!({ "error": "dashboard must be a list of tile ids, or null" });
                }
            }

            let timezone = match req.get("timezone") {
                None => None,
                Some(value) => match value.as_str() {
                    Some(value) => Some(value.trim().to_string()),
                    None => return json!({ "error": "timezone must be an IANA timezone name" }),
                },
            };

            let has_latitude = req.get("latitude").is_some();
            let has_longitude = req.get("longitude").is_some();
            if has_latitude != has_longitude {
                return json!({ "error": "latitude and longitude must be changed together" });
            }
            if has_latitude {
                match (
                    req.get("latitude").and_then(Value::as_f64),
                    req.get("longitude").and_then(Value::as_f64),
                ) {
                    (Some(latitude), Some(longitude))
                        if (-90.0..=90.0).contains(&latitude)
                            && (-180.0..=180.0).contains(&longitude) =>
                    {
                        position = Some(crate::house::project::Position {
                            latitude,
                            longitude,
                        });
                    }
                    _ => return json!({ "error": "that is not a place on Earth" }),
                }
            }
            if req.get("clear_position").and_then(Value::as_bool) == Some(true) {
                position = None;
            }
            if req.get("testing_mode").is_some() {
                return json!({
                    "error": "whole-house Testing Mode was replaced by isolated test sessions"
                });
            }

            // Last validation and first mutation. Everything above can refuse without leaving a
            // half-saved identity or position behind.
            if let Some(timezone) = timezone {
                if timezone.is_empty() {
                    crate::house::clock::reset();
                } else if let Err(error) = crate::house::clock::configure(&timezone) {
                    return json!({ "error": error });
                }
                settings.timezone = timezone;
            }
            rt.project.settings = settings;
            rt.project.position = position;
            house_settings_json(&rt)
        }

        ("POST", "/testing-mode") => {
            json!({
                "error": "whole-house Testing Mode was replaced by POST /tests/sessions and the x-juno-test-session header"
            })
        }

        // A bounded, newest-first live diagnostic trail. It lives in Runtime so this works for
        // every transport/driver and the configurator never has to scrape a terminal.
        ("GET", "/logs") => {
            let limit = param("limit")
                .and_then(|value| value.parse::<usize>().ok())
                .unwrap_or(250);
            json!({ "entries": rt.lock().recent_logs(limit) })
        }

        // How loud each driver is, and which of them may be adjusted. Separate from `/drivers`
        // — which is a page about what is installed and reaches the registry to answer it —
        // because the Logs page asks this every time somebody opens the level menu, and it must
        // not depend on a network the controller may not have.
        ("GET", "/log-levels") => {
            let chosen = crate::log::chosen();
            let rt = rt.lock();
            let drivers: Vec<Value> = rt
                .available_drivers()
                .into_iter()
                .map(|d| {
                    json!({
                        "driver_id": d.driver_id,
                        "name": d.name,
                        "level": crate::log::lower(&crate::log::level_for(&d.driver_id)),
                        // Whether its manifest offered the control at all. A driver that did
                        // not is shown at its level and left alone, rather than given a menu
                        // that quietly changes nothing.
                        "adjustable": crate::log::adjustable(&d.driver_id),
                        "chosen": chosen.contains_key(&d.driver_id),
                        "devices": d.devices,
                    })
                })
                .collect();
            json!({ "drivers": drivers })
        }

        // Turn one driver up or down. `level: null` clears the choice and hands the driver back
        // to whatever its manifest asked for.
        ("POST", "/log-levels") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let Some(driver) = req.get("driver").and_then(Value::as_str) else {
                return json!({ "error": "driver is required" });
            };
            if !crate::log::adjustable(driver) {
                return json!({
                    "error": format!("{driver} does not declare a log level, so it cannot be changed")
                });
            }
            let level = match req.get("level") {
                None | Some(Value::Null) => None,
                Some(value) => match value.as_str().and_then(crate::log::parse) {
                    Some(level) => Some(level),
                    None => {
                        return json!({
                            "error": "level must be error, warn, info, debug, trace, or null"
                        });
                    }
                },
            };
            crate::log::choose(driver, level);
            // Written through immediately rather than with the next project save: a level is
            // set while somebody is watching a log, and a controller restarted mid-investigation
            // must come back at the level they were watching at.
            if let Some(store) = store
                && let Err(e) = store.lock().set_driver_log_levels(&crate::log::chosen())
            {
                tracing::error!("could not save the driver log levels: {e:#}");
            }
            json!({ "ok": true, "level": crate::log::lower(&crate::log::level_for(driver)) })
        }

        // What the house has to say to a person. Unread by default, because that is what a
        // badge counts and what a phone or a television is asking for; `?all=1` is for a
        // screen showing the history.
        //
        // There is no separate notification socket. This is a view like any other, so the
        // existing `/events` revision already wakes every client that draws it — see the note
        // above `events_route`. A push transport is a reader of this, not a second bus.
        ("GET", "/notifications") => {
            let all = param("all").is_some_and(|v| v == "1" || v == "true");
            json!({ "notifications": rt.lock().notifications(all) })
        }

        // Read receipt. No id dismisses everything unread, which is the "clear all" a list
        // needs and is otherwise a round trip per row.
        ("POST", "/notifications/dismiss") => {
            let id = serde_json::from_slice::<Value>(body)
                .ok()
                .and_then(|req| req.get("id").and_then(Value::as_u64));
            json!({ "ok": rt.lock().dismiss_notification(id) })
        }

        // Ground-truth request/result pairs are controller data, not browser preferences. Keep
        // every saved revision and deliberately omit candidate-run output so an optimizer can
        // read stable benchmark cases without accidentally treating a model answer as truth.
        ("GET", "/ai-benchmarks") => {
            let Some(store) = store else {
                return json!({ "error": "benchmark storage is unavailable" });
            };
            match store.lock().meta("ai_benchmarks_v2") {
                Ok(value) => {
                    let cases: Vec<Value> = value
                        .as_deref()
                        .and_then(|raw| serde_json::from_str(raw).ok())
                        .unwrap_or_default();
                    json!({ "cases": cases, "count": cases.len() })
                }
                Err(error) => json!({ "error": format!("could not read benchmarks: {error}") }),
            }
        }

        ("POST", "/ai-benchmarks") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let Some(incoming) = req.get("cases").and_then(Value::as_array) else {
                return json!({ "error": "cases must be an array" });
            };
            if incoming.len() > 500 {
                return json!({ "error": "at most 500 benchmark cases may be saved at once" });
            }
            let mut clean = Vec::with_capacity(incoming.len());
            for case in incoming {
                match benchmark_case(case) {
                    Ok(case) => clean.push(case),
                    Err(error) => return json!({ "error": error }),
                }
            }
            let Some(store) = store else {
                return json!({ "error": "benchmark storage is unavailable" });
            };
            let store = store.lock();
            let mut saved: Vec<Value> = match store.meta("ai_benchmarks_v2") {
                Ok(value) => value
                    .as_deref()
                    .and_then(|raw| serde_json::from_str(raw).ok())
                    .unwrap_or_default(),
                Err(error) => {
                    return json!({ "error": format!("could not read benchmarks: {error}") });
                }
            };
            for case in clean {
                let id = case["id"].as_str().unwrap_or_default();
                let revision = case["benchmark"]["revision"].as_u64().unwrap_or_default();
                if let Some(existing) = saved.iter_mut().find(|candidate| {
                    candidate["id"].as_str() == Some(id)
                        && candidate["benchmark"]["revision"].as_u64() == Some(revision)
                }) {
                    *existing = case;
                } else {
                    saved.push(case);
                }
            }
            saved.sort_by(|left, right| {
                left["id"]
                    .as_str()
                    .cmp(&right["id"].as_str())
                    .then_with(|| {
                        left["benchmark"]["revision"]
                            .as_u64()
                            .cmp(&right["benchmark"]["revision"].as_u64())
                    })
            });
            match serde_json::to_string(&saved)
                .map_err(|error| error.to_string())
                .and_then(|encoded| {
                    store
                        .set_meta("ai_benchmarks_v2", &encoded)
                        .map_err(|e| e.to_string())
                }) {
                Ok(()) => json!({ "ok": true, "count": saved.len() }),
                Err(error) => json!({ "error": format!("could not save benchmarks: {error}") }),
            }
        }

        // Explicit management surface for durable assistant memory. Ordinary project/snapshot
        // responses expose only a count; audit conversation stays behind this deliberate read.
        ("GET", "/memories") => {
            let rt = rt.lock();
            let scope = param("scope").map(|v| v.to_lowercase());
            let person = param("person");
            let kind = param("kind").map(|v| v.to_lowercase());
            let source = param("source").map(|v| v.to_lowercase());
            let subject_kind = param("subject_kind").map(|v| v.to_lowercase());
            let subject = param("subject").map(|v| v.to_lowercase());
            let mut memories: Vec<_> = rt
                .project
                .memories
                .iter()
                .filter(|memory| {
                    let scope_ok = scope.as_deref().is_none_or(|wanted| {
                        serde_json::to_value(memory.scope)
                            .ok()
                            .and_then(|v| v.as_str().map(str::to_string))
                            .as_deref()
                            == Some(wanted)
                    });
                    let person_ok = person.as_deref().is_none_or(|wanted| {
                        memory
                            .person
                            .as_deref()
                            .is_some_and(|owner| owner.eq_ignore_ascii_case(wanted))
                    });
                    let kind_ok = kind.as_deref().is_none_or(|wanted| {
                        serde_json::to_value(memory.kind)
                            .ok()
                            .and_then(|v| v.as_str().map(str::to_string))
                            .as_deref()
                            == Some(wanted)
                    });
                    let source_ok = source.as_deref().is_none_or(|wanted| {
                        serde_json::to_value(memory.source)
                            .ok()
                            .and_then(|v| v.as_str().map(str::to_string))
                            .as_deref()
                            == Some(wanted)
                    });
                    let subject_ok = subject_kind.as_deref().is_none_or(|wanted| {
                        serde_json::to_value(&memory.subject)
                            .ok()
                            .and_then(|v| v.get("kind").and_then(Value::as_str).map(str::to_string))
                            .as_deref()
                            == Some(wanted)
                    });
                    let exact_subject_ok =
                        subject
                            .as_deref()
                            .is_none_or(|wanted| match &memory.subject {
                                crate::house::working_memory::MemorySubject::House => {
                                    wanted == "house"
                                }
                                crate::house::working_memory::MemorySubject::Room(id) => {
                                    wanted == format!("room:{id}")
                                }
                                crate::house::working_memory::MemorySubject::Device(id) => {
                                    wanted == format!("device:{id}")
                                }
                                crate::house::working_memory::MemorySubject::Scene(id) => {
                                    wanted == format!("scene:{id}")
                                }
                                crate::house::working_memory::MemorySubject::Person(name) => {
                                    wanted == format!("person:{}", name.to_lowercase())
                                }
                            });
                    scope_ok && person_ok && kind_ok && source_ok && subject_ok && exact_subject_ok
                })
                .cloned()
                .collect();
            memories.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
            json!({ "memories": memories, "count": memories.len() })
        }

        ("POST", "/memory") => {
            let Ok(mut write) =
                serde_json::from_slice::<crate::house::working_memory::MemoryWrite>(body)
            else {
                return json!({ "error": "body must be a memory document" });
            };
            // The management interfaces are the only callers of this endpoint. AI writes travel
            // through the tool gate, where explicit/inferred provenance is retained.
            write.source = crate::house::working_memory::MemorySource::Manual;
            let now = crate::house::automation::unix_now();
            let evidence = crate::house::working_memory::MemoryEvidence {
                at: now,
                surface: "ui".into(),
                person: write.person.clone(),
                room: None,
                session_id: None,
                messages: vec![crate::house::working_memory::EvidenceMessage {
                    role: crate::house::working_memory::EvidenceRole::User,
                    content: format!("Manual memory edit: {}", write.summary),
                }],
            };
            let mut rt = rt.lock();
            let before = rt.project.clone();
            match rt.project.upsert_memory(write, Some(evidence), now) {
                Ok(id) => {
                    if let Some(store) = store
                        && let Err(error) = store.lock().save_project(&rt.project)
                    {
                        rt.project = before;
                        return json!({ "error": format!("could not save memory: {error}") });
                    }
                    json!({ "ok": true, "memory": id })
                }
                Err(error) => json!({ "error": error }),
            }
        }

        ("POST", "/memory/forget") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let Some(id) = req
                .get("memory")
                .or_else(|| req.get("id"))
                .and_then(Value::as_u64)
            else {
                return json!({ "error": "memory is required" });
            };
            let mut rt = rt.lock();
            let before = rt.project.clone();
            if !rt.project.forget_memory(id as u32) {
                return json!({ "error": format!("no memory {id}") });
            }
            if let Some(store) = store
                && let Err(error) = store.lock().save_project(&rt.project)
            {
                rt.project = before;
                return json!({ "error": format!("could not forget memory: {error}") });
            }
            json!({ "ok": true })
        }

        ("POST", "/memories/match") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let calls = req
                .get("calls")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let person = req.get("person").and_then(Value::as_str);
            let daypart = req.get("daypart").and_then(Value::as_str);
            let rt = rt.lock();
            let room = req
                .get("room")
                .and_then(Value::as_str)
                .and_then(|name| ai::resolve_room(&rt.project, name).ok());
            let matches = matching_preference_memories(&rt, &calls, room, person, daypart);
            json!({ "matched": !matches.is_empty(), "memories": matches })
        }

        // What is going on that could not be answered inside a request.
        ("GET", "/jobs") => json!({ "jobs": jobs.list() }),
        ("GET", "/job") => match param("id").and_then(|id| jobs.get(&id)) {
            Some(job) => job,
            None => json!({ "error": "no such job" }),
        },
        ("POST", "/job/cancel") => match param("id") {
            // Stops between steps rather than mid-socket — see `job`. Saying so plainly beats
            // a caller assuming the download died the instant they asked.
            Some(id) if jobs.cancel(&id) => json!({ "ok": true, "stopping": id }),
            Some(_) => json!({ "error": "no job of that id is running" }),
            None => json!({ "error": "id is required" }),
        },

        ("GET", "/tools") => read_ai_system_config(store)
            .map(|config| effective_tools(&config))
            .unwrap_or_else(|_| ai::tools()),

        ("GET", "/ai-system") => {
            let config = match read_ai_system_config(store) {
                Ok(config) => config,
                Err(error) => return json!({ "error": error }),
            };
            let rt = rt.lock();
            let room = param("room").and_then(|name| ai::resolve_room(&rt.project, &name).ok());
            let daypart = param("daypart").as_deref().and_then(ai::Daypart::named);
            let person = param("person");
            let whole_house = param("scope").as_deref() == Some("house");
            ai_system_document(&rt, &config, room, daypart, person.as_deref(), whole_house)
        }

        ("POST", "/ai-system") => {
            let Ok(request) = serde_json::from_slice::<AiSystemSave>(body) else {
                return json!({ "error": "body must be an AI system configuration" });
            };
            let Some(store) = store else {
                return json!({ "error": "AI configuration storage is unavailable" });
            };
            let current = match read_ai_system_config(Some(store)) {
                Ok(config) => config,
                Err(error) => return json!({ "error": error }),
            };
            let next = match normalized_ai_system_config(&rt.lock(), current, request) {
                Ok(config) => config,
                Err(error) => return json!({ "error": error }),
            };
            let encoded = match serde_json::to_string(&next) {
                Ok(encoded) => encoded,
                Err(error) => {
                    return json!({ "error": format!("could not encode AI configuration: {error}") });
                }
            };
            match store.lock().set_meta(AI_SYSTEM_CONFIG_KEY, &encoded) {
                Ok(()) => json!({ "ok": true, "updated_at": next.updated_at }),
                Err(error) => {
                    json!({ "error": format!("could not save AI configuration: {error}") })
                }
            }
        }

        ("GET", "/rooms") => {
            let mut rt = rt.lock();
            ai::execute(
                &mut rt,
                &ai::ToolCall {
                    name: "list_rooms".into(),
                    // The AI tool is intentionally compact. This private directory is the richer
                    // contract feed used by deterministic parsing in the AI service.
                    arguments: json!({ "detail": true }),
                },
                &ai::Ctx::room_only(None),
            )
        }

        ("GET", "/room") => {
            let Some(name) = param("name") else {
                return json!({ "error": "name is required" });
            };
            let mut rt = rt.lock();
            ai::execute(
                &mut rt,
                &ai::ToolCall {
                    name: "get_room".into(),
                    arguments: json!({ "room": name }),
                },
                &ai::Ctx::room_only(None),
            )
        }

        ("GET", "/context/graph") => {
            let rt = rt.lock();
            let graph =
                crate::house::context_graph::ContextGraph::current(&rt, param("person").as_deref());
            serde_json::to_value(graph).unwrap_or_else(|e| json!({ "error": e.to_string() }))
        }

        ("GET", "/prompt") => {
            let config = read_ai_system_config(store).unwrap_or_default();
            let rt = rt.lock();
            let room = param("room").and_then(|r| ai::resolve_room(&rt.project, &r).ok());
            // `daypart` comes from the caller because the caller is the one with a real
            // local clock — core's own wall time is a fixed offset that is wrong twice a
            // year (see `automation::tz_offset`). It is matched against a fixed set rather
            // than interpolated, so a query string can never write the prompt.
            let daypart = param("daypart").as_deref().and_then(ai::Daypart::named);
            // Which tier is asking. `room` is the default and is what the assistant downstairs
            // reads: one room, byte-stable between turns so its KV cache survives. `house` is the
            // frontier tier's prompt — every room, the weather, the clock, and far fewer
            // instructions, because a request only reaches it when the small one could not.
            let whole_house = param("scope").as_deref() == Some("house");
            let prompt = configured_prompt(&rt, &config, room, daypart, None, None, whole_house)
                .unwrap_or_else(|_| {
                    if whole_house {
                        ai::house_prompt(&rt, room, daypart)
                    } else {
                        ai::system_prompt(&rt, room, daypart)
                    }
                });
            json!({ "prompt": prompt, "scope": if whole_house { "house" } else { "room" } })
        }

        ("POST", "/prompt") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let config = read_ai_system_config(store).unwrap_or_default();
            let rt = rt.lock();
            let room = req
                .get("room")
                .and_then(Value::as_str)
                .and_then(|name| ai::resolve_room(&rt.project, name).ok());
            let daypart = req
                .get("daypart")
                .and_then(Value::as_str)
                .and_then(ai::Daypart::named);
            let person = req.get("person").and_then(Value::as_str);
            let said = req.get("said").and_then(Value::as_str);
            let whole_house = req.get("scope").and_then(Value::as_str) == Some("house");
            let prompt = configured_prompt(&rt, &config, room, daypart, person, said, whole_house)
                .unwrap_or_else(|_| {
                    if whole_house {
                        ai::house_prompt_for_query(&rt, room, daypart, person, said)
                    } else {
                        ai::system_prompt_for_query(&rt, room, daypart, person, said)
                    }
                });
            json!({ "prompt": prompt, "scope": if whole_house { "house" } else { "room" } })
        }

        // Learned spoken shortcuts are executable configuration, separate from both prose memory
        // and conversation history. Retrieval may be fuzzy only in shadow mode; execution requires
        // an exact active phrase, the same reviewed context, and the current project fingerprint.
        ("GET", "/learned-intents") => {
            let Some(store) = store else {
                return json!({ "error": "learned-intent storage is unavailable" });
            };
            match store.lock().learned_intents() {
                Ok(intents) => json!({ "intents": intents, "count": intents.len() }),
                Err(error) => {
                    json!({ "error": format!("could not list learned intents: {error}") })
                }
            }
        }

        ("POST", "/learned-intents/match") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let said = req.get("said").and_then(Value::as_str).unwrap_or_default();
            if said.trim().is_empty() {
                return json!({ "error": "said is required" });
            }
            let context = crate::house::learned_intent::ResolutionContext {
                room: req
                    .get("room")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .into(),
                person: req
                    .get("person")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .into(),
                daypart: req
                    .get("daypart")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .into(),
                standalone: req
                    .get("standalone")
                    .and_then(Value::as_bool)
                    .unwrap_or(true),
            };
            if !context.standalone {
                return json!({ "hit": null, "shadow": null });
            }
            let project = crate::house::learned_intent::project_fingerprint(&rt.lock().project);
            let Some(store) = store else {
                return json!({ "error": "learned-intent storage is unavailable" });
            };
            match store.lock().match_learned_intent(said, &context, &project) {
                Ok((hit, shadow)) => json!({
                    "hit": hit.map(|intent| json!({
                        "id": intent.id,
                        "support": intent.support,
                        "last_used_at": intent.last_used_at,
                    })),
                    "shadow": shadow.map(|(intent, score)| json!({
                        "id": intent.id, "score": score,
                    })),
                }),
                Err(error) => {
                    json!({ "error": format!("could not match learned intent: {error}") })
                }
            }
        }

        ("POST", "/learned-intents/execute") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let requested_id = req.get("id").and_then(Value::as_i64);
            let said = req.get("said").and_then(Value::as_str).unwrap_or_default();
            let context = crate::house::learned_intent::ResolutionContext {
                room: req
                    .get("room")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .into(),
                person: req
                    .get("person")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .into(),
                daypart: req
                    .get("daypart")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .into(),
                standalone: req
                    .get("standalone")
                    .and_then(Value::as_bool)
                    .unwrap_or(true),
            };
            if said.trim().is_empty() || !context.standalone {
                return json!({ "error": "an exact standalone phrase is required" });
            }
            let Some(store) = store else {
                return json!({ "error": "learned-intent storage is unavailable" });
            };
            let mut rt = rt.lock();
            let project = crate::house::learned_intent::project_fingerprint(&rt.project);
            let held = store.lock();
            let Ok((active, shadow)) = held.match_learned_intent(said, &context, &project) else {
                return json!({ "error": "could not revalidate learned intent" });
            };
            let Some(intent) = active else {
                if requested_id.is_some() {
                    return json!({ "error": "learned intent is stale or no longer matches" });
                }
                return json!({
                    "ok": false,
                    "candidate": null,
                    "shadow": shadow.map(|(intent, score)| json!({
                        "id": intent.id, "score": score,
                    })),
                });
            };
            if requested_id.is_some_and(|id| id != intent.id) {
                return json!({ "error": "learned intent is stale or no longer matches" });
            }
            let id = intent.id;
            if !crate::house::learned_intent::safe_calls(&intent.calls) {
                return json!({ "error": "learned intent is not safe to execute" });
            }
            let call_value = &intent.calls[0];
            let Some(name) = call_value.get("name").and_then(Value::as_str) else {
                return json!({ "error": "learned intent has no tool name" });
            };
            let call = ai::ToolCall {
                name: name.into(),
                arguments: call_value
                    .get("arguments")
                    .cloned()
                    .unwrap_or_else(|| json!({})),
            };
            let room = req
                .get("room")
                .and_then(Value::as_str)
                .and_then(|room| ai::resolve_room(&rt.project, room).ok());
            let person = req
                .get("person")
                .and_then(Value::as_str)
                .map(str::to_string);
            let evidence = conversation_evidence(&req, &rt, room);
            let result = ai::execute(
                &mut rt,
                &call,
                &ai::Ctx {
                    room,
                    surface: surface_of(&req),
                    store: Some(&held),
                    person,
                    evidence,
                },
            );
            record_intent(Some(&held), &call, &result, room, &req);
            if result.get("ok").and_then(Value::as_bool) == Some(true) {
                let _ = held.mark_learned_intent_used(id, crate::house::automation::unix_now());
            }
            json!({
                "ok": result.get("ok").and_then(Value::as_bool).unwrap_or(false),
                "candidate": id,
                "call": call_value,
                "result": result,
            })
        }

        ("POST", "/learned-intents/forget") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let Some(id) = req.get("id").and_then(Value::as_i64) else {
                return json!({ "error": "id is required" });
            };
            let Some(store) = store else {
                return json!({ "error": "learned-intent storage is unavailable" });
            };
            match store.lock().forget_learned_intent(id) {
                Ok(removed) => json!({ "ok": true, "removed": removed }),
                Err(error) => {
                    json!({ "error": format!("could not forget learned intent: {error}") })
                }
            }
        }

        ("POST", "/resolutions/record") => {
            let Ok(mut record) =
                serde_json::from_slice::<crate::house::learned_intent::ResolutionRecord>(body)
            else {
                return json!({ "error": "body must be a resolution record" });
            };
            if record.said.trim().is_empty() {
                return json!({ "error": "said is required" });
            }
            record.project_fingerprint =
                crate::house::learned_intent::project_fingerprint(&rt.lock().project);
            record.cacheable = record.cacheable
                && record.context.standalone
                && crate::house::learned_intent::safe_calls(&record.calls);
            let Some(store) = store else {
                return json!({ "error": "resolution storage is unavailable" });
            };
            match store.lock().record_resolution(record) {
                Ok(record) => json!({
                    "ok": true, "resolution": record.id, "reviewed": record.reviewed,
                }),
                Err(error) => json!({ "error": format!("could not record resolution: {error}") }),
            }
        }

        ("GET", "/resolutions/pending") => {
            let Some(store) = store else {
                return json!({ "error": "resolution storage is unavailable" });
            };
            let limit = param("limit")
                .and_then(|value| value.parse::<usize>().ok())
                .unwrap_or(10);
            match store.lock().pending_resolutions(limit) {
                Ok(resolutions) => json!({ "resolutions": resolutions }),
                Err(error) => json!({ "error": format!("could not read resolutions: {error}") }),
            }
        }

        ("POST", "/resolutions/review") => {
            let Ok(review) =
                serde_json::from_slice::<crate::house::learned_intent::ResolutionReview>(body)
            else {
                return json!({ "error": "body must be a resolution review" });
            };
            let Some(store) = store else {
                return json!({ "error": "resolution storage is unavailable" });
            };
            match store.lock().review_resolution(&review) {
                Ok(intent) => json!({ "ok": true, "intent": intent }),
                Err(error) => json!({ "error": format!("could not review resolution: {error}") }),
            }
        }

        // Full conversations have an explicit lifecycle, not a clock-based expiry. The model sees
        // a relevance/recency projection whose size is bounded by its prompt budget.
        ("GET", "/conversations") => {
            let Some(store) = store else {
                return json!({ "error": "conversation storage is unavailable" });
            };
            match store.lock().conversations() {
                Ok(conversations) => json!({
                    "conversations": conversations,
                    "count": conversations.len(),
                }),
                Err(error) => json!({ "error": format!("could not list conversations: {error}") }),
            }
        }

        ("POST", "/conversation/context") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let Some(raw_id) = req.get("conversation").and_then(Value::as_str) else {
                return json!({ "error": "conversation is required" });
            };
            let id = match crate::house::conversation::clean_id(raw_id) {
                Ok(id) => id,
                Err(error) => return json!({ "error": error }),
            };
            let Some(store) = store else {
                return json!({ "error": "conversation storage is unavailable" });
            };
            let query = req.get("said").and_then(Value::as_str).unwrap_or_default();
            let budget = req
                .get("budget_chars")
                .and_then(Value::as_u64)
                .unwrap_or(12_000) as usize;
            match store.lock().conversation(&id) {
                Ok(Some(conversation)) => {
                    let turns = conversation.prompt_turns(query, budget);
                    let messages = turns
                        .iter()
                        .flat_map(|turn| {
                            let mut messages = vec![json!({
                                "role": "user", "content": turn.said,
                                "at": turn.at, "room": turn.room, "person": turn.person,
                            })];
                            if !turn.reply.is_empty() {
                                messages.push(json!({
                                    "role": "assistant", "content": turn.reply, "at": turn.at,
                                }));
                            }
                            messages
                        })
                        .collect::<Vec<_>>();
                    json!({
                        "ok": true,
                        "conversation": id,
                        "messages": messages,
                        "references": conversation.prompt_references(),
                        "stored_turns": conversation.turns.len(),
                        "prompt_turns": turns.len(),
                        "updated_at": conversation.updated_at,
                    })
                }
                Ok(None) => json!({
                    "ok": true, "conversation": id, "messages": [], "references": [],
                    "stored_turns": 0, "prompt_turns": 0,
                }),
                Err(error) => json!({ "error": format!("could not read conversation: {error}") }),
            }
        }

        ("POST", "/conversation/turn") => {
            let Ok(mut write) =
                serde_json::from_slice::<crate::house::conversation::ConversationWrite>(body)
            else {
                return json!({ "error": "body must be a conversation turn" });
            };
            let id = match crate::house::conversation::clean_id(&write.conversation) {
                Ok(id) => id,
                Err(error) => return json!({ "error": error }),
            };
            write.conversation = id.clone();
            let Some(store) = store else {
                return json!({ "error": "conversation storage is unavailable" });
            };
            let store = store.lock();
            let now = crate::house::automation::unix_now();
            let mut conversation = match store.conversation(&id) {
                Ok(Some(conversation)) => conversation,
                Ok(None) => crate::house::conversation::Conversation::new(id.clone(), now),
                Err(error) => {
                    return json!({ "error": format!("could not read conversation: {error}") });
                }
            };
            if let Err(error) = conversation.remember(write, now) {
                return json!({ "error": error });
            }
            match store.save_conversation(&conversation) {
                Ok(()) => json!({
                    "ok": true, "conversation": id, "turns": conversation.turns.len(),
                    "references": conversation.prompt_references().len(),
                }),
                Err(error) => json!({ "error": format!("could not save conversation: {error}") }),
            }
        }

        ("POST", "/conversation/forget") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let Some(raw_id) = req.get("conversation").and_then(Value::as_str) else {
                return json!({ "error": "conversation is required" });
            };
            let id = match crate::house::conversation::clean_id(raw_id) {
                Ok(id) => id,
                Err(error) => return json!({ "error": error }),
            };
            let Some(store) = store else {
                return json!({ "error": "conversation storage is unavailable" });
            };
            match store.lock().forget_conversation(&id) {
                Ok(removed) => json!({ "ok": true, "removed": removed }),
                Err(error) => json!({ "error": format!("could not forget conversation: {error}") }),
            }
        }

        ("POST", "/call") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let Some(name) = req.get("name").and_then(Value::as_str) else {
                return json!({ "error": "name is required" });
            };
            let mut rt = rt.lock();
            let room = req
                .get("room")
                .and_then(Value::as_str)
                .and_then(|r| ai::resolve_room(&rt.project, r).ok());
            let call = ai::ToolCall {
                name: name.to_string(),
                arguments: req.get("arguments").cloned().unwrap_or(json!({})),
            };
            // The store is held for the whole call rather than fetched inside the handler: a
            // tool either has history available or does not, and finding out halfway through
            // would leave half an answer.
            let held = store.map(|s| s.lock());
            let person = req
                .get("person")
                .and_then(Value::as_str)
                .map(str::to_string);
            let evidence = conversation_evidence(&req, &rt, room);
            let project_before = is_learning_tool(name).then(|| rt.project.clone());
            let mut result = rt.attributed_to(crate::runtime::By::from_request(&req), |rt| {
                ai::execute(
                    rt,
                    &call,
                    &ai::Ctx {
                        room,
                        surface: surface_of(&req),
                        store: held.as_deref(),
                        person,
                        evidence,
                    },
                )
            });
            if is_learning_tool(name)
                && result.get("ok").and_then(Value::as_bool) == Some(true)
                && let Some(store) = held.as_deref()
                && let Err(error) = store.save_project(&rt.project)
            {
                if let Some(before) = project_before {
                    rt.project = before;
                }
                result = json!({ "error": format!("could not save correction: {error}") });
            }
            record_intent(held.as_deref(), &call, &result, room, &req);
            result
        }

        // A model that decides to dim three lights emits three tool calls in *one* message.
        // Sending them one at a time is three round trips and three separate grabs of the
        // runtime lock, with the house half-changed in between if one fails. Take them
        // together: same order, same lock, one answer.
        ("POST", "/calls") | ("POST", "/calls/guarded") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            // Accept a bare array too — it is what anyone writes first.
            let calls = req
                .get("calls")
                .or(Some(&req))
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            if calls.is_empty() {
                return json!({ "error": "calls must be a non-empty array" });
            }
            let mut rt = rt.lock();
            let room = req
                .get("room")
                .and_then(Value::as_str)
                .and_then(|r| ai::resolve_room(&rt.project, r).ok());

            // The deterministic tier must not race a preference edit and must not pay one HTTP
            // request to ask before paying another to act. Hold the same runtime snapshot across
            // the guard and execution. A match returns the evidence without touching the house;
            // the AI service then gives that preference to its reasoning tier.
            if path == "/calls/guarded" {
                let person = req.get("person").and_then(Value::as_str);
                let daypart = req.get("daypart").and_then(Value::as_str);
                let matches = matching_preference_memories(&rt, &calls, room, person, daypart);
                if !matches.is_empty() {
                    return json!({ "matched": true, "memories": matches, "results": [] });
                }
            }

            let held = store.map(|s| s.lock());
            let person = req
                .get("person")
                .and_then(Value::as_str)
                .map(str::to_string);
            let evidence = conversation_evidence(&req, &rt, room);
            let has_learning = calls.iter().any(|call| {
                call.get("name")
                    .and_then(Value::as_str)
                    .is_some_and(is_learning_tool)
            });
            let project_before = has_learning.then(|| rt.project.clone());
            // Around the whole batch rather than each call: a model that dims three lights emits
            // one message, and all three rows have the same author. See `Runtime::attributed_to`.
            let by = crate::runtime::By::from_request(&req);
            let mut results: Vec<Value> = rt.attributed_to(by, |rt| {
                calls
                    .iter()
                    .map(|c| {
                        let started = std::time::Instant::now();
                        let Some(name) = c.get("name").and_then(Value::as_str) else {
                            return json!({ "error": "each call needs a name" });
                        };
                        let call = ai::ToolCall {
                            name: name.to_string(),
                            arguments: c.get("arguments").cloned().unwrap_or(json!({})),
                        };
                        let result = ai::execute(
                            rt,
                            &call,
                            &ai::Ctx {
                                room,
                                surface: surface_of(&req),
                                store: held.as_deref(),
                                person: person.clone(),
                                evidence: evidence.clone(),
                            },
                        );
                        record_intent(held.as_deref(), &call, &result, room, &req);
                        // Carry the name back. The caller has to pair each result with the
                        // `tool_call_id` the model gave it, and position alone is a bug waiting
                        // for the first time someone filters this list.
                        json!({
                            "name": name,
                            "result": result,
                            "seconds": started.elapsed().as_secs_f64(),
                        })
                    })
                    .collect()
            });
            let learned = results.iter().any(|entry| {
                entry
                    .get("name")
                    .and_then(Value::as_str)
                    .is_some_and(is_learning_tool)
                    && entry
                        .get("result")
                        .and_then(|result| result.get("ok"))
                        .and_then(Value::as_bool)
                        == Some(true)
            });
            if learned
                && let Some(store) = held.as_deref()
                && let Err(error) = store.save_project(&rt.project)
            {
                if let Some(before) = project_before {
                    rt.project = before;
                }
                for entry in &mut results {
                    if entry
                        .get("name")
                        .and_then(Value::as_str)
                        .is_some_and(is_learning_tool)
                    {
                        entry["result"] =
                            json!({ "error": format!("could not save correction: {error}") });
                    }
                }
            }
            if path == "/calls/guarded" {
                json!({ "matched": false, "memories": [], "results": results })
            } else {
                json!({ "results": results })
            }
        }

        ("GET", "/automations") => {
            let rt = rt.lock();
            // Which rules keep being reversed by hand comes along with the list rather than
            // living on its own page: the place you decide to keep a rule is the place you are
            // already looking at it.
            let regrets = store
                .and_then(|s| crate::house::insight::regrets(&rt, &s.lock()).ok())
                .unwrap_or_default();
            json!({ "automations": automations_json(&rt), "regrets": regrets })
        }

        ("GET", "/scheduled-tasks") => {
            let rt = rt.lock();
            let owner = param("owner").unwrap_or_default();
            let room = param("room").and_then(|value| value.parse::<u32>().ok());
            let preference = room.and_then(|room| {
                store
                    .and_then(|store| store.lock().load_sleep_preferences().ok())
                    .and_then(|preferences| preferences.get(&owner, room).cloned())
                    .map(|target| {
                        crate::house::scheduled::sanitize_sleep_target(&rt, room, &target)
                    })
            });
            json!({
                "tasks": scheduled_tasks_json(&rt),
                "sounds": crate::house::scheduled::BUILTIN_SOUNDS.iter().map(|(id, label)| {
                    json!({ "id": id, "label": label })
                }).collect::<Vec<_>>(),
                "sleep_preference": preference,
            })
        }

        ("POST", "/alarm") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            create_alarm(&mut rt.lock(), &req, surface_of(&req))
        }

        ("POST", "/timer") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            create_countdown(&mut rt.lock(), &req, surface_of(&req))
        }

        ("POST", "/sleep-timer") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let mut house = rt.lock();
            let held = store.map(|store| store.lock());
            create_sleep_timer(&mut house, held.as_deref(), &req, surface_of(&req))
        }

        ("POST", "/scheduled-task/cancel") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let Some(id) = req
                .get("task")
                .and_then(Value::as_u64)
                .and_then(|id| u32::try_from(id).ok())
            else {
                return json!({ "error": "task is required" });
            };
            if rt.lock().cancel_scheduled_task(id) {
                json!({ "ok": true, "cancelled": id })
            } else {
                json!({ "error": format!("no scheduled task {id}") })
            }
        }

        ("POST", "/scheduled-task/dismiss") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let Some(id) = req
                .get("task")
                .and_then(Value::as_u64)
                .and_then(|id| u32::try_from(id).ok())
            else {
                return json!({ "error": "task is required" });
            };
            if rt.lock().dismiss_scheduled_task(id) {
                json!({ "ok": true, "dismissed": id })
            } else {
                json!({ "error": format!("scheduled task {id} is not ringing") })
            }
        }

        ("POST", "/scheduled-task/snooze") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let Some(id) = req
                .get("task")
                .and_then(Value::as_u64)
                .and_then(|id| u32::try_from(id).ok())
            else {
                return json!({ "error": "task is required" });
            };
            let seconds = req
                .get("seconds")
                .and_then(Value::as_u64)
                .and_then(|value| u32::try_from(value).ok());
            match rt.lock().snooze_alarm(id, seconds) {
                Ok(due) => json!({ "ok": true, "snoozed": id, "due": due }),
                Err(error) => json!({ "error": error }),
            }
        }

        ("POST", "/scheduled-task/add-time") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let Some(id) = req
                .get("task")
                .and_then(Value::as_u64)
                .and_then(|id| u32::try_from(id).ok())
            else {
                return json!({ "error": "task is required" });
            };
            let Some(seconds) = req
                .get("seconds")
                .and_then(Value::as_u64)
                .and_then(|value| u32::try_from(value).ok())
            else {
                return json!({ "error": "seconds is required" });
            };
            match rt.lock().add_time_to_timer(id, seconds) {
                Ok(due) => json!({ "ok": true, "task": id, "due": due }),
                Err(error) => json!({ "error": error }),
            }
        }

        ("POST", "/alarm/preview") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let mut rt = rt.lock();
            let room = match requested_room(&rt, &req) {
                Ok(room) => room,
                Err(error) => return json!({ "error": error }),
            };
            let sound = req
                .get("sound")
                .and_then(Value::as_str)
                .unwrap_or("classic");
            let volume = req.get("volume").and_then(Value::as_u64).unwrap_or(70);
            let Ok(volume) = u8::try_from(volume) else {
                return json!({ "error": "volume must be between 0 and 100" });
            };
            match rt.preview_alarm_sound(room, sound, volume) {
                Ok(()) => json!({ "ok": true, "sound": sound, "room": room }),
                Err(error) => json!({ "error": error }),
            }
        }

        // The compact, durable explanation of how a rule got here. Raw state history remains on
        // its own endpoint/table; this is the reviewable lifecycle — proposal through replay,
        // review, activation and real executions.
        ("GET", "/automations/audit") => {
            let Some(store) = store else {
                return json!({ "entries": [], "error": "no store" });
            };
            let limit = param("limit")
                .and_then(|n| n.parse::<usize>().ok())
                .unwrap_or(40)
                .clamp(1, 200);
            match store.lock().automation_audit(limit) {
                Ok(entries) => json!({ "entries": entries }),
                Err(e) => json!({ "error": e.to_string() }),
            }
        }

        // Floorplan-derived ideas from the dedicated, read-only AI setup pass. The AI server
        // can inspect and simulate, but this is the only write it receives: durable proposals
        // waiting for an installer. Each document is independently re-verified here so a model
        // cannot skip its own preview and nothing is activated by generation alone.
        ("POST", "/automation/setup/proposals") => {
            let Some(store) = store else {
                return json!({ "error": "no store — initial setup proposals cannot be kept" });
            };
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let Some(candidates) = req.get("proposals").and_then(Value::as_array) else {
                return json!({ "error": "proposals must be a list" });
            };
            if candidates.is_empty() {
                return json!({ "error": "the AI did not return any automation proposals" });
            }
            if candidates.len() > 8 {
                return json!({ "error": "initial setup is limited to eight focused proposals" });
            }
            let rt = rt.lock();
            if rt.project.world.is_empty() || rt.project.world.placements.is_empty() {
                return json!({ "error": "draw the floor plan and place devices before running AI setup" });
            }
            let store = store.lock();
            let now = crate::house::automation::unix_now();
            let mut staged = Vec::new();
            let mut rejected = Vec::new();
            for (index, candidate) in candidates.iter().enumerate() {
                let Some(doc) = candidate.get("automation") else {
                    rejected
                        .push(json!({ "index": index, "error": "missing automation document" }));
                    continue;
                };
                let draft = match serde_json::from_value::<crate::house::automation::Automation>(
                    doc.clone(),
                ) {
                    Ok(draft) => draft,
                    Err(error) => {
                        rejected.push(json!({ "index": index, "error": format!("could not read rule: {error}") }));
                        continue;
                    }
                };
                let why = candidate.get("why").and_then(Value::as_str).unwrap_or("");
                match crate::house::insight::stage_initial_setup(&rt, &store, draft, why, now) {
                    Ok((suggestion, verification)) => {
                        let mut item = suggestion_json(&rt, &suggestion);
                        item["verification"] =
                            serde_json::to_value(verification).unwrap_or(Value::Null);
                        staged.push(item);
                    }
                    Err(error) => rejected.push(json!({
                        "index": index,
                        "name": doc.get("name").and_then(Value::as_str),
                        "error": error,
                    })),
                }
            }
            if staged.is_empty() {
                return json!({ "error": "no new proposal passed Core verification", "rejected": rejected });
            }
            json!({ "ok": true, "proposals": staged, "rejected": rejected })
        }

        // The editor posts the rule document itself — the same shape stored on disk and the
        // same shape the assistant will emit. An `id` means replace that rule rather than add
        // one, so reopening a rule and saving it does not leave a copy behind.
        ("POST", "/automation") => {
            let Ok(doc) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let replace = doc
                .get("id")
                .and_then(Value::as_u64)
                .map(|i| i as u32)
                .filter(|i| *i != 0);
            let rule: crate::house::automation::Automation = match serde_json::from_value(doc) {
                Ok(a) => a,
                Err(e) => return json!({ "error": format!("could not read that rule: {e}") }),
            };
            let rule_name = rule.name.clone();
            let mut rt = rt.lock();
            let held = store.map(|store| store.lock());
            let verification = crate::house::insight::verify(
                &rt,
                held.as_deref(),
                &rule,
                crate::house::automation::unix_now(),
            );
            if !verification.ok {
                record_automation_audit(
                    held.as_deref(),
                    "verified",
                    "ui",
                    replace,
                    None,
                    &rule_name,
                    "invalid",
                    json!({ "verification": verification }),
                );
                return json!({
                    "error": verification.problems.join("; "),
                    "verification": verification,
                });
            }
            let outcome = match replace {
                Some(id) => rt.replace_automation(id, rule).map(|_| id),
                None => rt.add_automation(rule),
            };
            match outcome {
                Ok(id) => {
                    let phase = if replace.is_some() {
                        "changed"
                    } else {
                        "activated"
                    };
                    let name = rt
                        .automation(id)
                        .map(|a| a.name.clone())
                        .unwrap_or_default();
                    record_automation_audit(
                        held.as_deref(),
                        phase,
                        "ui",
                        Some(id),
                        None,
                        &name,
                        verification.status,
                        json!({ "verification": verification }),
                    );
                    json!({ "ok": true, "automation": id, "verification": verification })
                }
                Err(problems) => {
                    record_automation_audit(
                        held.as_deref(),
                        "activated",
                        "ui",
                        replace,
                        None,
                        &rule_name,
                        "refused",
                        json!({ "problems": problems }),
                    );
                    json!({ "error": problems.join("; ") })
                }
            }
        }

        // Full preflight, without installing anything. The editor calls this before save and
        // records exactly the result it showed the person; callers can make their own policy for
        // advisory findings while malformed or unsupported rules remain plainly invalid.
        ("POST", "/automation/verify") => {
            let Ok(doc) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let rule: crate::house::automation::Automation = match serde_json::from_value(doc) {
                Ok(rule) => rule,
                Err(e) => return json!({ "error": format!("could not read that rule: {e}") }),
            };
            let rt = rt.lock();
            let held = store.map(|store| store.lock());
            let verification = crate::house::insight::verify(
                &rt,
                held.as_deref(),
                &rule,
                crate::house::automation::unix_now(),
            );
            record_automation_audit(
                held.as_deref(),
                "verified",
                "ui",
                (rule.id != 0).then_some(rule.id),
                None,
                &rule.name,
                verification.status,
                json!({ "verification": verification }),
            );
            json!({ "ok": verification.ok, "verification": verification })
        }

        // The same preview powers the rule editor and the assistant. It is advisory rather than
        // a second validator: geometry can tell us what a rule reaches, not what somebody
        // intends to automate.
        ("POST", "/automation/preview") => {
            let Ok(doc) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let rt = rt.lock();
            let conditions_hold =
                serde_json::from_value::<crate::house::automation::Automation>(doc.clone())
                    .ok()
                    .map(|rule| rt.automation_conditions_hold(&rule));
            let preview = rt.project.world.preview_automation(
                &rt.project,
                rt.all_state(),
                &doc,
                conditions_hold,
            );
            let held = store.map(|store| store.lock());
            record_automation_audit(
                held.as_deref(),
                "previewed",
                "ui",
                doc.get("id")
                    .and_then(Value::as_u64)
                    .map(|id| id as u32)
                    .filter(|id| *id != 0),
                None,
                doc.get("name").and_then(Value::as_str).unwrap_or_default(),
                "ok",
                json!({ "spatial": preview }),
            );
            preview
        }

        ("POST", "/automation/enable") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let Some(id) = req.get("automation").and_then(Value::as_u64) else {
                return json!({ "error": "automation is required" });
            };
            let enabled = req.get("enabled").and_then(Value::as_bool).unwrap_or(true);
            let mut rt = rt.lock();
            if rt.set_automation_enabled(id as u32, enabled) {
                let name = rt
                    .automation(id as u32)
                    .map(|a| a.name.clone())
                    .unwrap_or_default();
                let held = store.map(|store| store.lock());
                record_automation_audit(
                    held.as_deref(),
                    if enabled { "enabled" } else { "disabled" },
                    "ui",
                    Some(id as u32),
                    None,
                    &name,
                    "ok",
                    json!({ "enabled": enabled }),
                );
                json!({ "ok": true, "enabled": enabled })
            } else {
                json!({ "error": format!("no automation {id}") })
            }
        }

        // -- suggestions -------------------------------------------------------------------
        //
        // Rules the household already follows by hand, read out of history. Mined on a schedule
        // by the background thread; these only look at what it found and act on an answer.
        ("GET", "/suggestions") => {
            let Some(store) = store else {
                return json!({ "error": "this controller is running without a store, so there is no history to learn from" });
            };
            let (rt, store) = (rt.lock(), store.lock());
            let now = crate::house::automation::unix_now();
            let pending = match crate::house::insight::pending(&rt, &store, now) {
                Ok(p) => p,
                Err(e) => return json!({ "error": e.to_string() }),
            };
            let initial_setup_started = store.suggestions().unwrap_or_default().iter().any(|row| {
                serde_json::from_str::<Value>(&row.doc)
                    .ok()
                    .and_then(|doc| doc.get("kind").and_then(Value::as_str).map(str::to_owned))
                    .as_deref()
                    == Some("initial_setup")
            });
            let (events, oldest) = store.history_span().unwrap_or((0, None));
            json!({
                "suggestions": pending.iter().map(|s| suggestion_with_replay(&rt, &store, s)).collect::<Vec<_>>(),
                // Durable across reloads and restarts. Once every setup idea has been decided,
                // this is how the configurator distinguishes "reviewed" from "never run".
                "initial_setup_started": initial_setup_started,
                // So the UI can say "still learning — three days of history" instead of showing
                // an empty list that reads as broken.
                "events": events,
                "observed_days": oldest.map(|o| (now - o) / 86_400).unwrap_or(0),
                "window_days": crate::house::insight::WINDOW_DAYS,
            })
        }

        // -- review ------------------------------------------------------------------------
        //
        // Nothing mined is ever put to the household unreviewed. The reviewer is not here: it
        // lives in the `ai` layer, reads these two endpoints, and posts a verdict back. Core
        // still does not know an LLM exists — it knows only that something looked at a routine
        // and said yes, no, or yes-with-changes.
        // What one device has actually said, newest first.
        //
        // Bringing a driver up is mostly asking "did anything come back", and until now the
        // answer lived only in the log the controller prints. The two store reads behind this
        // were written and never called from anywhere — a history nobody could see.
        //
        // State and events together and interleaved, because the question is chronological. A
        // device that reported a level and then a button press did those in an order, and two
        // separate lists make somebody reconstruct it.
        ("GET", "/device/activity") => {
            let Some(store) = store else {
                return json!({ "error": "no store" });
            };
            let Some(binding) =
                param("binding").and_then(|b| b.parse::<crate::house::project::BindingId>().ok())
            else {
                return json!({ "error": "binding is required" });
            };
            let limit = param("limit")
                .and_then(|l| l.parse::<usize>().ok())
                .unwrap_or(40)
                .min(200);

            let store = store.lock();
            let mut rows: Vec<Value> = Vec::new();
            if let Ok(states) = store.recent(binding, limit) {
                rows.extend(states.into_iter().map(|(at, key, value)| {
                    json!({ "at": at, "kind": "state", "name": key, "value": value })
                }));
            }
            if let Ok(events) = store.recent_events(binding, limit) {
                rows.extend(events.into_iter().map(|(at, name, args)| {
                    json!({ "at": at, "kind": "event", "name": name, "value": args })
                }));
            }
            // Newest first, and the two reads arrive already sorted within themselves — this is
            // the merge, not a sort of unordered data.
            rows.sort_by(|a, b| {
                b["at"]
                    .as_i64()
                    .unwrap_or(0)
                    .cmp(&a["at"].as_i64().unwrap_or(0))
            });
            rows.truncate(limit);
            json!({ "activity": rows })
        }

        // The whole house's history, newest first — what happened, as opposed to `GET /logs`,
        // which is what the controller observed while doing it. Rooms and bindings in one feed,
        // because "the living room went to the Roku and its receiver switched input" is one story
        // and reading it as two lists is how somebody reconstructs the order by hand.
        //
        // Names are resolved here rather than in the browser: a row is about a binding id, and a
        // feed of four hundred of them would otherwise make the page join every one against the
        // project itself.
        ("GET", "/history") => {
            let Some(store) = store else {
                return json!({ "error": "no store" });
            };
            let limit = param("limit")
                .and_then(|l| l.parse::<usize>().ok())
                .unwrap_or(500)
                .min(5_000);
            let (rt, store) = (rt.lock(), store.lock());
            match store.house_history(limit) {
                Ok(rows) => json!({
                    "history": rows.iter().map(|row| {
                        let binding = row.binding.and_then(|b| rt.project.binding(b));
                        let device = binding.and_then(|b| rt.project.device(b.device));
                        // Which room this happened in, for every row rather than only the rows
                        // that are *about* a room: a light's row names no room, but the light is
                        // in one, and "what happened in the bedroom" is the question somebody
                        // brings to a history. Resolved here because the binding→room direction
                        // is a scan of every room's binding list — see `Project::room_of` — and
                        // doing it in the browser is that scan once per row.
                        let room = row
                            .room
                            .or_else(|| row.binding.and_then(|b| rt.project.room_of(b)))
                            .and_then(|r| rt.project.room(r));
                        json!({
                            "at": row.at,
                            "kind": row.kind,
                            "key": row.key,
                            "value": row.value,
                            "cause": row.cause,
                            "actor": row.actor,
                            // Who, and from what. Empty rather than absent for an unattributed
                            // row, for the same reason `room_name` is: a column sorts and filters
                            // on a string and can do neither on a hole.
                            "person": row.person.clone().unwrap_or_default(),
                            "origin": row.origin.clone().unwrap_or_default(),
                            "binding": row.binding,
                            "room": row.room,
                            // Empty rather than absent for a row belonging to no room — a bridge
                            // in a cupboard, a rule that fired about the whole house. A column
                            // sorts and filters on a string; it cannot do either on a hole.
                            "room_name": room.map(|r| r.title.clone()).unwrap_or_default(),
                            // What to call it: the device and, where a device has more than one
                            // binding, which of them. A room row names the room.
                            "subject": match (device, room) {
                                (Some(device), _) => match binding {
                                    Some(b) if b.name != device.name =>
                                        format!("{} · {}", device.name, b.name),
                                    _ => device.name.clone(),
                                },
                                (None, Some(room)) => room.title.clone(),
                                (None, None) => "House".to_string(),
                            },
                        })
                    }).collect::<Vec<_>>(),
                }),
                Err(e) => json!({ "error": e.to_string() }),
            }
        }

        ("GET", "/suggestions/unreviewed") => {
            let Some(store) = store else {
                return json!({ "error": "no store" });
            };
            let (rt, store) = (rt.lock(), store.lock());
            match crate::house::insight::awaiting_review(&rt, &store) {
                Ok(list) => json!({
                    "routines": list.iter().map(|s| for_review(&rt, &store, s)).collect::<Vec<_>>(),
                    // The house itself, as context. A reviewer judging whether a routine makes
                    // sense needs to know what is in the rooms it touches — that is the whole
                    // difference between this pass and the arithmetic that produced the routine.
                    "house": house_digest(&rt),
                    // What people keep asking for and not getting. The clearest statement of what
                    // a household wants the house to do, and invisible in an effects-only history:
                    // a request that fails changes nothing, so it leaves no other trace.
                    "unmet": store
                        .unmet_requests(
                            crate::house::automation::unix_now()
                                - crate::house::insight::WINDOW_DAYS * 86_400,
                            12,
                        )
                        .unwrap_or_default(),
                    // Rules that are already wrong, with the shape of the disagreement — so a
                    // review pass can propose the fix instead of only judging new routines.
                    "regrets": crate::house::insight::regrets_with_pattern(
                        &rt, &store, crate::house::automation::unix_now(),
                    ).unwrap_or_default(),
                }),
                Err(e) => json!({ "error": e.to_string() }),
            }
        }

        // A routine something *proposed*, rather than one a detector found.
        //
        // The other half of the miner. Core measures the claim the proposal makes about the past
        // and refuses it if the claim does not hold — so a model gets the creativity and none of
        // the arithmetic, and cannot assert a habit that did not happen.
        ("POST", "/suggestions/propose") => {
            let Some(store) = store else {
                return json!({ "error": "no store" });
            };
            let Ok(proposal) = serde_json::from_slice::<crate::house::insight::Proposal>(body)
            else {
                return json!({ "error": "a proposal needs a routine and a checkable claim" });
            };
            let (rt, store) = (rt.lock(), store.lock());
            let now = crate::house::automation::unix_now();
            match crate::house::insight::propose(&rt, &store, &proposal, now) {
                Ok(s) => json!({
                    "ok": true,
                    "routine": s.id,
                    "rule": ai::describe(&rt, &s.draft),
                    // Core's numbers, not the proposer's. This is the whole point.
                    "evidence": s.evidence,
                    "support": s.support,
                    "days": s.days,
                    "confidence": (s.precision * 100.0).round() as i64,
                    "note": "stored, and waiting for review before anybody is asked",
                }),
                // Refusals carry their reason because a proposer that keeps being turned away for
                // the same thing is a prompt that needs fixing, and that is invisible otherwise.
                Err(refused) => {
                    record_automation_audit(
                        Some(&store),
                        "proposed",
                        "assistant",
                        None,
                        None,
                        &proposal.routine.name,
                        "refused",
                        json!({ "because": proposal.because, "error": refused.because,
                            "detail": refused.detail }),
                    );
                    json!({ "error": refused.because, "detail": refused.detail })
                }
            }
        }

        // ------------------------------------------------------------------------------------
        // What the house has been told about itself
        // ------------------------------------------------------------------------------------
        //
        // Prose about a room, proposed by the assistant and gated the same way a routine is. See
        // `house::memory` for why prose is the one channel that needs a gate of its own: a note
        // saying what the house *should do* would be a routine that nothing measured and nobody
        // agreed to, arriving through a door with no lock on it.
        ("POST", "/notes/propose") => {
            let Some(store) = store else {
                return json!({ "error": "no store" });
            };
            let Ok(proposal) = serde_json::from_slice::<crate::house::memory::Proposal>(body)
            else {
                return json!({ "error": "a note needs a room and something to remember" });
            };
            let (rt, store) = (rt.lock(), store.lock());
            let now = crate::house::automation::unix_now();
            match crate::house::memory::propose(&rt, &store, &proposal, now) {
                Ok(note) => json!({
                    "ok": true,
                    "note": note.id,
                    "remembered": note.note,
                    "about": note.room,
                    "next": "waiting for review — nothing reads it until then",
                }),
                Err(refused) => json!({ "error": refused.because, "detail": refused.detail }),
            }
        }

        ("POST", "/context/notes/propose") => {
            let Some(store) = store else {
                return json!({ "error": "no store" });
            };
            let Ok(proposal) = serde_json::from_slice::<crate::house::memory::ObjectProposal>(body)
            else {
                return json!({ "error": "a note needs a graph subject and something to remember" });
            };
            let (rt, store) = (rt.lock(), store.lock());
            let now = crate::house::automation::unix_now();
            match crate::house::memory::propose_about(&rt, &store, &proposal, now) {
                Ok(note) => json!({
                    "ok": true,
                    "note": note.id,
                    "remembered": note.note,
                    "about": note.room,
                    "next": "waiting for review — nothing reads it until then",
                }),
                Err(refused) => json!({ "error": refused.because, "detail": refused.detail }),
            }
        }

        ("GET", "/notes") => {
            let Some(store) = store else {
                return json!({ "error": "no store" });
            };
            let (rt, store) = (rt.lock(), store.lock());
            let review = param("review");
            match store.notes(review.as_deref()) {
                Ok(list) => {
                    let graph = crate::house::context_graph::ContextGraph::current(&rt, None);
                    json!({
                        "notes": list.iter().map(|n| {
                            let room = rt.project.rooms.iter().find(|r| r.key == n.room);
                            let entity = graph.node(&n.room);
                            json!({
                                "id": n.id,
                                "room": room.map(|r| r.title.clone()).unwrap_or_else(|| n.room.clone()),
                                "subject": entity.map(|entity| entity.id.clone())
                                    .or_else(|| room.map(|room| format!("room:{}", room.id))),
                                "subject_kind": entity.map(|entity| entity.kind.clone())
                                    .or_else(|| room.map(|_| "room".to_string())),
                                "note": n.note,
                                "because": n.because,
                                "review": n.review,
                                "review_notes": n.review_notes,
                                "at": n.at,
                                // Whether the house is actually reading it, which is not the same as
                                // whether it was approved: a room can be edited by hand afterwards.
                                "in_use": room.is_some_and(|r| r.context.learned.contains(&n.note))
                                    || rt.project.context_notes.iter().any(|known| known.id == n.id),
                            })
                        }).collect::<Vec<_>>()
                    })
                }
                Err(e) => json!({ "error": e.to_string() }),
            }
        }

        ("GET", "/notes/unreviewed") => {
            let Some(store) = store else {
                return json!({ "error": "no store" });
            };
            let (rt, store) = (rt.lock(), store.lock());
            match crate::house::memory::awaiting_review(&rt, &store) {
                Ok(list) => json!({ "notes": list }),
                Err(e) => json!({ "error": e.to_string() }),
            }
        }

        ("POST", "/notes/review") => {
            let Some(store) = store else {
                return json!({ "error": "no store" });
            };
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let Some(id) = req.get("note").and_then(Value::as_i64) else {
                return json!({ "error": "which note?" });
            };
            let verdict = req.get("verdict").and_then(Value::as_str).unwrap_or("");
            let notes = req.get("notes").and_then(Value::as_str).unwrap_or("");
            let mut rt = rt.lock();
            let store = store.lock();
            let now = crate::house::automation::unix_now();
            // Two verdicts, not four. A note is either worth believing or it is not — there is no
            // useful "amend" (a reviewer that wants different words should reject this and propose
            // its own) and no "hold", because a note does not get more true with more evidence.
            let result = match verdict {
                "approve" => crate::house::memory::approve(&mut rt, &store, id, notes, now),
                "reject" => crate::house::memory::reject(&mut rt, &store, id, notes, now),
                _ => return json!({ "error": "verdict must be approve or reject" }),
            };
            match result {
                Ok(true) => {
                    if let Err(e) = store.save_project(&rt.project) {
                        return json!({ "error": format!("could not save: {e}") });
                    }
                    json!({ "ok": true, "note": id, "review": verdict })
                }
                Ok(false) => json!({ "error": format!("no note {id}") }),
                Err(e) => json!({ "error": e.to_string() }),
            }
        }

        ("POST", "/notes/forget") => {
            let Some(store) = store else {
                return json!({ "error": "no store" });
            };
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let Some(id) = req.get("note").and_then(Value::as_i64) else {
                return json!({ "error": "which note?" });
            };
            let mut rt = rt.lock();
            let store = store.lock();
            match crate::house::memory::forget(&mut rt, &store, id) {
                Ok(true) => {
                    let _ = store.save_project(&rt.project);
                    json!({ "ok": true, "forgotten": id })
                }
                Ok(false) => json!({ "error": format!("no note {id}") }),
                Err(e) => json!({ "error": e.to_string() }),
            }
        }

        // Rules the household keeps undoing, with the *shape* of the disagreement — by weekday and
        // by hour. Enough for a reviewer to propose the amendment rather than leaving somebody to
        // interpret a counter.
        ("GET", "/automations/regrets") => {
            let Some(store) = store else {
                return json!({ "regrets": [] });
            };
            let (rt, store) = (rt.lock(), store.lock());
            let now = crate::house::automation::unix_now();
            match crate::house::insight::regrets_with_pattern(&rt, &store, now) {
                Ok(regrets) => json!({ "regrets": regrets }),
                Err(e) => json!({ "error": e.to_string() }),
            }
        }

        ("POST", "/suggestions/review") => {
            let Some(store) = store else {
                return json!({ "error": "no store" });
            };
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let Some(id) = req.get("routine").and_then(Value::as_i64) else {
                return json!({ "error": "routine is required" });
            };
            let verdict: crate::house::insight::Verdict = match serde_json::from_value(req.clone())
            {
                Ok(v) => v,
                Err(e) => return json!({ "error": format!("could not read that verdict: {e}") }),
            };
            let (rt, store) = (rt.lock(), store.lock());
            match crate::house::insight::record_review(&rt, &store, id, &verdict) {
                Ok(review) => json!({ "ok": true, "review": review.tag() }),
                Err(e) => {
                    record_automation_audit(
                        Some(&store),
                        "reviewed",
                        "reviewer",
                        None,
                        Some(id),
                        "",
                        "refused",
                        json!({ "verdict": verdict.verdict, "error": e }),
                    );
                    json!({ "error": e })
                }
            }
        }

        // -- speaking up ---------------------------------------------------------------------

        // Whether now is a good time to say something unprompted, and in which room.
        //
        // Polled by the `ai` layer. Core decides *when* because it is the only thing that knows
        // who is about, what is playing, and when anybody last asked it for anything.
        ("GET", "/moment") => {
            let (rt, last) = (rt.lock(), last_offer(store));
            let moment = rt.moment(last);
            let offerable = store
                .and_then(|s| {
                    let store = s.lock();
                    crate::house::insight::pending(
                        &rt,
                        &store,
                        crate::house::automation::unix_now(),
                    )
                    .ok()
                })
                .unwrap_or_default();
            json!({
                "moment": moment,
                // What there would be to say, if now is a good time. One at a time: a household
                // asked two questions in a row has been ambushed rather than consulted.
                "offer": offerable.first().map(|s| json!({
                    "id": s.id,
                    "say": s.to_say(),
                    "rule": ai::describe(&rt, &s.draft),
                    "because": s.evidence,
                })),
                "waiting": offerable.len(),
            })
        }

        // Note that a routine was put to somebody. Keeps the once-a-day promise across a
        // restart, which a timestamp held only in the speaking layer would not.
        ("POST", "/suggestions/offered") => {
            let Some(store) = store else {
                return json!({ "error": "no store" });
            };
            let store = store.lock();
            let now = crate::house::automation::unix_now();
            match store.set_meta("last_offer_at", &now.to_string()) {
                Ok(()) => json!({ "ok": true, "at": now }),
                Err(e) => json!({ "error": e.to_string() }),
            }
        }

        // Mine now rather than waiting for the hour. For the configurator's "look again" button
        // and for anyone watching a detector's output on a real house.
        ("POST", "/suggestions/refresh") => {
            let Some(store) = store else {
                return json!({ "error": "no store" });
            };
            let (rt, store) = (rt.lock(), store.lock());
            let now = crate::house::automation::unix_now();
            match crate::house::insight::mine_and_save(&rt, &store, now) {
                Ok(pending) => {
                    let (events, oldest) = store.history_span().unwrap_or((0, None));
                    json!({
                        "ok": true,
                        "suggestions": pending.iter().map(|s| suggestion_json(&rt, s)).collect::<Vec<_>>(),
                        "events": events,
                        "observed_days": oldest.map(|o| (now - o) / 86_400).unwrap_or(0),
                    })
                }
                Err(e) => json!({ "error": e.to_string() }),
            }
        }

        ("POST", "/suggestions/accept") => {
            let Some(store) = store else {
                return json!({ "error": "no store" });
            };
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let Some(id) = req.get("suggestion").and_then(Value::as_i64) else {
                return json!({ "error": "suggestion is required" });
            };
            let (mut rt, store) = (rt.lock(), store.lock());
            accept_suggestion(&mut rt, &store, id)
        }

        // Edit a staged proposal in place. This deliberately cannot create an automation: the
        // revised document remains in the review queue until a later, explicit accept request.
        ("POST", "/suggestions/revise") => {
            let Some(store) = store else {
                return json!({ "error": "no store" });
            };
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let Some(id) = req.get("suggestion").and_then(Value::as_i64) else {
                return json!({ "error": "suggestion is required" });
            };
            let Some(document) = req.get("automation") else {
                return json!({ "error": "automation is required" });
            };
            let draft = match serde_json::from_value::<crate::house::automation::Automation>(
                document.clone(),
            ) {
                Ok(draft) => draft,
                Err(error) => {
                    return json!({ "error": format!("could not read that rule: {error}") });
                }
            };
            let note = req.get("note").and_then(Value::as_str).unwrap_or("");
            let source = if req.get("source").and_then(Value::as_str) == Some("ai") {
                "ai"
            } else {
                "ui"
            };
            let (rt, store) = (rt.lock(), store.lock());
            match crate::house::insight::revise_suggestion(
                &rt,
                &store,
                id,
                draft,
                note,
                source,
                crate::house::automation::unix_now(),
            ) {
                Ok((suggestion, verification)) => json!({
                    "ok": true,
                    "suggestion": suggestion_json(&rt, &suggestion),
                    "verification": verification,
                }),
                Err(error) => json!({ "error": error }),
            }
        }

        ("POST", "/suggestions/dismiss") => {
            let Some(store) = store else {
                return json!({ "error": "no store" });
            };
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let Some(id) = req.get("suggestion").and_then(Value::as_i64) else {
                return json!({ "error": "suggestion is required" });
            };
            // Snoozing carries a deadline; dismissing does not, and never asks again.
            let days = req.get("snooze_days").and_then(Value::as_i64);
            let store = store.lock();
            let (status, until) = match days {
                Some(d) if d > 0 => ("snoozed", crate::house::automation::unix_now() + d * 86_400),
                _ => ("dismissed", 0),
            };
            match store.set_suggestion_status(id, status, until) {
                Ok(true) => {
                    record_automation_audit(
                        Some(&store),
                        status,
                        "ui",
                        None,
                        Some(id),
                        "",
                        "ok",
                        json!({ "until": until }),
                    );
                    json!({ "ok": true, "status": status })
                }
                Ok(false) => json!({ "error": format!("no suggestion {id}") }),
                Err(e) => json!({ "error": e.to_string() }),
            }
        }

        // Where the house is, for the rules that are really about daylight.
        ("POST", "/position") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let (Some(latitude), Some(longitude)) = (
                req.get("latitude").and_then(Value::as_f64),
                req.get("longitude").and_then(Value::as_f64),
            ) else {
                return json!({ "error": "latitude and longitude are both required" });
            };
            if !(-90.0..=90.0).contains(&latitude) || !(-180.0..=180.0).contains(&longitude) {
                return json!({ "error": "that is not a place on Earth" });
            }
            let mut rt = rt.lock();
            rt.project.position = Some(crate::house::project::Position {
                latitude,
                longitude,
            });
            let today = rt.sun_times_today();
            json!({ "ok": true, "sunrise": today.0, "sunset": today.1 })
        }

        // Make a sensor report something, so a rule can be demonstrated without waiting for
        // someone to physically walk into a room.
        ("POST", "/simulate") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let Some(device) = req.get("device").and_then(Value::as_u64) else {
                return json!({ "error": "device is required" });
            };
            let sensor_id = req
                .get("sensor_id")
                .and_then(Value::as_str)
                .unwrap_or("rs:200");
            let detected = req.get("detected").and_then(Value::as_bool).unwrap_or(true);

            let mut args = crate::driver::Args::new();
            args.insert(
                "body".into(),
                json!({ "thermostatList": [{ "remoteSensors": [
                    { "id": sensor_id, "capability": [
                        { "type": "occupancy", "value": detected.to_string() } ] }]}]}),
            );

            let mut rt = rt.lock();
            let at = rt.now();
            let issued = crate::house::command::Issued::new(
                crate::house::command::Command::Report {
                    device: device as u32,
                    note: "http_response".into(),
                    args,
                },
                crate::runtime::Cause::Device,
                at,
            );
            match issued.apply(&mut rt) {
                Ok(outcome) => json!({ "ok": true, "fired": outcome.fired }),
                Err(e) => json!({ "error": e }),
            }
        }

        // What is on the network and what could drive it — including drivers that are not
        // installed. Looking installs nothing: the answer says what *would* be fetched, and
        // the decision stays with whoever is reading it.
        // Whatever the last scan found, straight away. A listen window is seconds long, so
        // asking the network on every request would mean the configurator could not draw its
        // own page until it finished — and doing it under the runtime lock, as this used to,
        // stalled every other request in the house for the same seconds.
        ("GET", "/discover") => {
            let cache = survey.lock();
            let mut out = cache.snapshot();
            // One list. What a driver can see behind a bridge it has been set up on is the
            // same news as what a broadcast heard on the wire — "a new light appeared" is one
            // thought, and splitting it across two panes made the second one somewhere nobody
            // looked. See `HostCall::Offers`, and `pending_nodes` for the mesh half.
            //
            // Merged at read time rather than folded into the survey cache: these are live
            // state a driver restates on every bind, with none of the ageing a network sighting
            // needs, so a bulb paired at the hub shows up now rather than at the next scan.
            if let Some(found) = out.get_mut("found").and_then(|f| f.as_array_mut()) {
                found.extend(reported_finds(&rt.lock()));
            }
            // A controller that has never scanned should start one by being asked, so the
            // configurator loading is enough to fill the pane.
            if cache.finished_at.is_none() && !cache.scanning {
                drop(cache);
                start_scan(
                    rt,
                    survey,
                    crate::driver::catalog::Channel::asked_for(param("channel").as_deref())
                        == crate::driver::catalog::Channel::Beta,
                );
                out = json!({ "found": [], "scanning": true, "age_secs": null });
            }
            out
        }

        // Every driver that exists, installed or not, in one list.
        //
        // The configurator's driver search reads this: someone looking for "Roku" wants to
        // find it whether or not this controller has it yet, and wants to be told which.
        // Merged here rather than in the browser so "installed" means what the controller
        // says it means.
        ("GET", "/catalog") => {
            let channel = crate::driver::catalog::Channel::asked_for(param("channel").as_deref());
            let index = crate::driver::catalog::fetch_index(&channel.url()).ok();
            let rt = rt.lock();
            let core_version = semver::Version::parse(env!("CARGO_PKG_VERSION")).ok();

            // Which shelf a product sits on. The proxy contracts already carry a category —
            // `light` is lighting, `media_player` is av, `bridge` is system — so the catalog
            // groups by a taxonomy that is declared and validated rather than by one invented
            // here, and a new proxy joins a group without this code changing.
            let group_of = |kind: Option<&str>| -> Option<String> {
                let proxy = rt.proxies.get(kind?)?;
                (!proxy.category.is_empty()).then(|| proxy.category.clone())
            };
            // And what the shelf is called. From the contract rather than from a table in the
            // browser, so a new proxy arrives already named.
            let title_of = |kind: Option<&str>| -> Option<String> {
                rt.proxies.get(kind?).map(|p| p.title.clone())
            };

            let mut out: Vec<Value> = rt
                .available_drivers()
                .into_iter()
                .map(|d| {
                    json!({
                        "driver_id": d.driver_id, "name": d.name,
                        "manufacturer": d.manufacturer, "proxies": d.proxies,
                        "version": d.version, "parent": d.parent, "devices": d.devices,
                        "where": "local", "origin": d.origin,
                        // What product this is, what it is, and which shelf it goes on. See
                        // `DriverMeta::product` — a catalog lists products, and neither the
                        // name nor the class of one is readable off the driver that leads it.
                        "product": d.product, "kind": d.kind,
                        "group": group_of(d.kind.as_deref()),
                        "title": title_of(d.kind.as_deref()),
                        "variant_of": d.variant_of,
                        "connections": d.connections.iter()
                            .map(|c| c.kind.clone()).collect::<Vec<_>>(),
                        // So the browser can keep core's own drivers out of a list of things
                        // to buy without keeping a list of their ids.
                        "runtime": d.runtime,
                        // And the exceptions, where shipping inside core says nothing about
                        // what a driver is — see `DriverDecl::internal`. Absent means decide
                        // from the runtime, which is every driver but one.
                        "internal": rt.manifest_of_driver(&d.driver_id)
                            .and_then(|m| m.driver.internal),
                    })
                })
                .collect();

            if let Some(index) = index {
                for e in &index.drivers {
                    if rt.driver_loaded(&e.id) {
                        continue;
                    }
                    // Only what this controller could actually run. Offering a build it would
                    // refuse to install is worse than not listing it.
                    let Some(release) = core_version.as_ref().and_then(|v| e.best_for(v)) else {
                        continue;
                    };
                    let kind = e.kind.clone().or_else(|| e.proxies.first().cloned());
                    out.push(json!({
                        "driver_id": e.id, "name": e.name, "manufacturer": e.manufacturer,
                        // The index carries this exactly so a catalog can show a product the
                        // way it is actually installed — see `catalog::Entry::parent`. Nulling
                        // it here meant a Hue bridge's ten devices arrived as ten siblings of
                        // the bridge rather than as what comes with it, and a reader had to
                        // guess the hierarchy back out of the id prefixes.
                        "proxies": e.proxies, "version": release.version, "parent": e.parent,
                        "devices": 0, "where": "remote", "repo": e.repo,
                        "size": release.size,
                        // The index carries these for the same reason it carries `parent`: half
                        // of what a catalog lists is not installed, and there is no manifest
                        // here to read them off. `kind` falls back to the first proxy for a row
                        // published before the field existed — the same fallback the manifest
                        // makes, made here so the browser never has to guess and never has to
                        // know how.
                        "product": e.product,
                        "kind": kind, "group": group_of(kind.as_deref()),
                        "title": title_of(kind.as_deref()),
                        "variant_of": e.variant_of, "connections": e.connections,
                        "runtime": e.runtime,
                    }));
                }
            }
            out.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
            json!({ "drivers": out })
        }

        // Adopt something a driver reported — the Add button on one of those rows.
        //
        // Its own door rather than the setup wizard, because there is no flow to run: the
        // driver already knows what it found and said so. The two kinds of child differ only in
        // where they end up — a `Candidate` is its own device with its own driver, adopted
        // under the bridge that reported it; a `Node` has no driver of its own and is installed
        // against its coordinator.
        ("POST", "/discover/adopt") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let Some(key) = req.get("id").and_then(Value::as_str) else {
                return json!({ "error": "id is required" });
            };
            let room = req.get("room").and_then(Value::as_str).unwrap_or_default();
            let mut rt = rt.lock();

            let found = reported_finds(&rt)
                .into_iter()
                .find(|row| row.get("address").and_then(Value::as_str) == Some(key));
            let Some(found) = found else {
                // Adopted a moment ago by somebody else, or the bridge stopped offering it.
                return json!({ "error": format!("nothing is offering `{key}` any more") });
            };
            let Some(reporter) = found.get("reported_by").and_then(Value::as_u64) else {
                return json!({ "error": "that find has no device behind it" });
            };
            let reporter = reporter as u32;

            let room_id = rt
                .project
                .rooms
                .iter()
                .find(|r| r.title.eq_ignore_ascii_case(room))
                .map(|r| r.id);

            // A mesh node.
            if let Some(node) = found
                .get("node")
                .and_then(Value::as_str)
                .filter(|n| !n.is_empty())
            {
                let driver = found
                    .get("installed")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                let offered = rt.pending_nodes().get(&driver).and_then(|list| {
                    list.iter()
                        .find(|(c, n)| *c == reporter && n.node == node)
                        .cloned()
                });
                let Some((coord, node)) = offered else {
                    return json!({ "error": format!("`{key}` is no longer offered") });
                };
                // No room named is not the same as "put it anywhere". What it used to do was
                // take the project's first room, which is the order somebody added rooms in
                // rather than anything about the device — so a panel's partition and its zones
                // arrived filed in whichever room sorted first.
                return match rt.adopt_node(&driver, coord, &node, room_id) {
                    Ok(device) => json!({ "device": device }),
                    Err(e) => json!({ "error": e }),
                };
            }

            // A device of its own, behind the bridge that reported it.
            let Some(candidate) = found.get("offer").cloned() else {
                return json!({ "error": "that find carries nothing to adopt" });
            };
            let Ok(candidate) = serde_json::from_value::<driver_sdk::Candidate>(candidate) else {
                return json!({ "error": "that find is not a device this controller can read" });
            };
            let driver_id = candidate.driver_id.clone();
            match rt.adopt_under(&candidate, &driver_id, room_id, None, Some(reporter)) {
                Ok(adopted) => json!({ "device": adopted.device }),
                Err(e) => json!({ "error": e }),
            }
        }

        // Ask again now.
        ("POST", "/discover/scan") => {
            let beta = crate::driver::catalog::Channel::asked_for(
                serde_json::from_slice::<Value>(body)
                    .ok()
                    .and_then(|v| v.get("channel").and_then(Value::as_str).map(str::to_string))
                    .as_deref(),
            ) == crate::driver::catalog::Channel::Beta;
            let started = start_scan(rt, survey, beta);
            json!({ "ok": true, "scanning": true, "started": started })
        }

        // Fetch and install one driver the survey offered. Separate from the survey on
        // purpose: a broadcast on a network must not be able to cause code to be downloaded
        // and loaded without someone saying yes.
        ("POST", "/discover/install") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let Some(driver_id) = req.get("driver_id").and_then(Value::as_str) else {
                return json!({ "error": "driver_id is required" });
            };
            let channel = crate::driver::catalog::Channel::asked_for(
                req.get("channel").and_then(Value::as_str),
            );
            // A named version is somebody choosing a build off a list — a rollback, or an
            // update they read the notes for. It is also a decision the controller must not
            // undo: taking a version by name pins the driver to it, and the automatic path
            // leaves pinned drivers alone until somebody clears the pin.
            let want = req
                .get("version")
                .and_then(Value::as_str)
                .map(str::to_string)
                .filter(|v| !v.trim().is_empty());
            // Core never waits. Fetching a package crosses the internet twice and can take
            // minutes over a bad link, so this starts the work and answers with its id —
            // whoever asked watches `/events` like they watch everything else.
            let dir = rt.lock().driver_dir();
            let house = Arc::clone(rt);
            let wanted = driver_id.to_string();
            let started = jobs.start(&house, "install", driver_id, {
                let house = Arc::clone(&house);
                move |progress| {
                    progress.note(format!("asking the catalog about {wanted}"));
                    let fetched = crate::discovery::survey::fetch_for_install(
                        &wanted,
                        channel,
                        &dir,
                        env!("CARGO_PKG_VERSION"),
                        want.as_deref(),
                    )?;
                    if progress.cancelled() {
                        return Ok(json!({ "cancelled": true }));
                    }
                    // The one step that needs the house, and it is the fast one.
                    progress.note("installing");
                    let installed = house.lock().install_fetched(fetched)?;
                    // Every driver the package carried, not just the one asked for: they came
                    // out of one artifact and the next update replaces all of them together,
                    // so a pin on the lead alone would be undone by a sibling being updated.
                    //
                    // And taking the newest by hand *clears* a pin, rather than leaving one
                    // behind that names a version this driver is no longer on. A row reading
                    // "held at 1.0.0" while 1.0.1 is loaded is worse than no label at all.
                    {
                        let house = house.lock();
                        for id in &installed {
                            house.set_pin(id, want.as_deref().unwrap_or(""));
                        }
                    }
                    Ok(json!({ "installed": installed }))
                }
            });
            json!({ "ok": true, "job": started })
        }

        // Everything installed, with what the catalog is offering for it, and what should
        // happen about the difference — see `catalog::Update`, which is where that is decided.
        //
        // Not decided here, and not decided again in the pane: the check that runs at start
        // takes builds without asking, so the page has to be badging exactly the same rule.
        // Two readings of "is this an update" is an update that installs itself under a house
        // that was never told.
        ("GET", "/drivers") => {
            let channel = crate::driver::catalog::Channel::asked_for(param("channel").as_deref());
            let core = semver::Version::parse(env!("CARGO_PKG_VERSION")).ok();
            // Unreachable registry is not an error. What is installed is still worth listing;
            // only "is it current" goes unanswered, and saying nothing beats guessing.
            //
            // The newest release published rather than the newest runnable one: a controller
            // too old for the newest build has to be told that is why, and `best_for` on its
            // own cannot tell "nothing newer" from "the newer one is out of reach".
            let offered: std::collections::BTreeMap<String, crate::driver::catalog::Release> =
                crate::driver::catalog::catalog_for(channel)
                    .ok()
                    .map(|index| {
                        index
                            .drivers
                            .iter()
                            .filter_map(|e| e.newest().map(|r| (e.id.clone(), r.clone())))
                            .collect()
                    })
                    .unwrap_or_default();

            let followed = crate::driver::github::links().installed;
            let rt = rt.lock();
            let drivers: Vec<Value> = rt
                .available_drivers()
                .into_iter()
                .map(|d| {
                    let mut out = serde_json::to_value(&d).unwrap_or(Value::Null);
                    // The repository it follows, when it follows one. Said on the row because
                    // it is where the next build of it will come from.
                    if let (Some(obj), Some(f)) = (out.as_object_mut(), followed.get(&d.driver_id)) {
                        obj.insert("github".into(), json!(f.repo));
                    }
                    if let (Some(obj), Some(release), Some(core)) = (
                        out.as_object_mut(),
                        offered.get(&d.driver_id),
                        core.as_ref(),
                    ) {
                        obj.insert("latest_version".into(), json!(release.version));
                        obj.insert("latest_commit".into(), json!(release.commit));
                        obj.insert(
                            "update".into(),
                            json!(release.update_from(&d.version, &d.commit, core)),
                        );
                    }
                    out
                })
                .collect();
            json!({ "drivers": drivers })
        }

        // Every build of one driver the catalog holds, newest first, with what each one says
        // about itself. What the version pane reads: the changelog somebody is deciding on,
        // and the older build they are going back to.
        //
        // Only on request. It is a fetch per driver, and the list page already asks the
        // catalog one question for all of them.
        ("GET", "/drivers/versions") => {
            let Some(driver_id) = param("driver_id") else {
                return json!({ "error": "driver_id is required" });
            };
            let channel = crate::driver::catalog::Channel::asked_for(param("channel").as_deref());
            // Read before the fetch, and not across it: this reaches out to the internet, and
            // nothing in the house should stop while somebody else's CDN answers.
            let (version, commit, pinned) = {
                let rt = rt.lock();
                let found = rt
                    .available_drivers()
                    .into_iter()
                    .find(|d| d.driver_id == driver_id);
                match found {
                    Some(d) => (d.version, d.commit, d.pinned),
                    None => (String::new(), String::new(), String::new()),
                }
            };
            let index = match crate::driver::catalog::catalog_for(channel) {
                Ok(index) => index,
                Err(e) => return json!({ "error": e }),
            };
            let Some(entry) = index.get(&driver_id) else {
                return json!({
                    "error": format!("no driver `{driver_id}` in the {} catalog", channel.name())
                });
            };
            let core = semver::Version::parse(env!("CARGO_PKG_VERSION")).ok();
            let mut releases: Vec<&crate::driver::catalog::Release> =
                entry.versions.iter().collect();
            releases.sort_by(|a, b| b.semver().cmp(&a.semver()));
            let releases: Vec<Value> = releases
                .into_iter()
                .map(|r| {
                    json!({
                        "version": r.version,
                        "commit": r.commit,
                        "size": r.size,
                        // Empty on a beta, always: a rolling build of `main` has no released
                        // version for a changelog section to be about.
                        "notes": r.notes,
                        "needs_core": r.core_req,
                        "runs_on": core.as_ref().is_some_and(|c| r.runs_on(c)),
                        // The build in the house. By commit where both sides have one,
                        // because on beta every build of an unreleased version reads the same
                        // number — and the manifest of a beta build reads the release it
                        // previews (`1.0.0`), not the build's own `1.0.0-beta.12`, so asking the
                        // version too marked the installed beta as not installed.
                        "installed": if r.commit.is_empty() || commit.is_empty() {
                            r.version == version
                        } else {
                            r.commit == commit
                        },
                        "update": core
                            .as_ref()
                            .map(|c| json!(r.update_from(&version, &commit, c))),
                    })
                })
                .collect();
            json!({
                "driver_id": driver_id,
                "channel": channel.name(),
                "installed": { "version": version, "commit": commit },
                "pinned": pinned,
                "releases": releases,
            })
        }

        // Say what a combo port is: one jack, and which of the contracts its driver offers it
        // is presenting. See `Runtime::set_binding_type`.
        ("POST", "/device/binding/type") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let Some(binding) = req.get("binding").and_then(Value::as_u64).map(|b| b as u32) else {
                return json!({ "error": "binding is required" });
            };
            let Some(want) = req.get("proxy_type").and_then(Value::as_str) else {
                return json!({ "error": "proxy_type is required" });
            };
            match rt.lock().set_binding_type(binding, want) {
                Ok(()) => json!({ "ok": true }),
                Err(e) => json!({ "error": e }),
            }
        }

        // Change which way in a device is reached over.
        //
        // Its own door rather than a property, because it is not one: a property is an answer
        // the driver asked for, and this is which of the driver's own declarations applies to
        // this unit. Changing it changes which socket core opens the moment it is saved.
        ("POST", "/device/connection") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let Some(device) = req.get("device").and_then(Value::as_u64).map(|d| d as u32) else {
                return json!({ "error": "device is required" });
            };
            let Some(control) = req.get("connection").and_then(Value::as_u64) else {
                return json!({ "error": "connection is required" });
            };
            let mut rt = rt.lock();
            // No explicit save: every non-GET route settles and persists — see `settle`.
            match rt.set_connection(device, control as crate::driver::manifest::LocalId) {
                Ok(()) => json!({ "ok": true }),
                Err(e) => json!({ "error": e }),
            }
        }

        // Hold a driver at the version it is on, or let it follow the catalog again.
        //
        // What a rollback leaves behind. Without it, going back to the build that worked lasts
        // until the next start, which walks the house straight onto the build it was rolled
        // back from — and the automatic path cannot tell a build nobody has seen from one
        // somebody has already rejected.
        ("POST", "/drivers/pin") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let Some(driver_id) = req.get("driver_id").and_then(Value::as_str) else {
                return json!({ "error": "driver_id is required" });
            };
            let version = req.get("version").and_then(Value::as_str).unwrap_or("");
            let rt = rt.lock();
            rt.set_pin(driver_id, version);
            json!({ "ok": true, "pinned": version })
        }

        // Install a package already on the controller — what the configurator calls after an
        // upload lands, and what a registry download uses.
        // A `.junodrv` sent as bytes, rather than a path on the controller.
        //
        // /drivers/install takes a path, which is only useful to someone with a shell on the
        // box. Dragging a file onto the configurator is the same act performed by someone who
        // has a browser, so the file has to arrive over the wire.
        //
        // Validated before it is written: `Package::read` checks the manifest against the
        // proxy contracts, so a file that would not install never lands on disk. Marked
        // sideloaded — nobody certified this — and never auto-updated.
        // Run a driver-declared action. Separate from /command on purpose — see
        // `crate::driver::manifest::ActionDecl` for why these are not proxy commands.
        ("POST", "/device/action") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let (Some(device), Some(action)) = (
                req.get("device").and_then(Value::as_u64),
                req.get("action").and_then(Value::as_str),
            ) else {
                return json!({ "error": "device and action are required" });
            };
            let args: crate::driver::Args = req
                .get("args")
                .and_then(|v| serde_json::from_value(v.clone()).ok())
                .unwrap_or_default();

            let mut rt = rt.lock();
            let mut events = Vec::new();
            match rt.action(device as u32, action, &args, &mut events) {
                Ok(()) => json!({ "ok": true, "events": events.len() }),
                Err(e) => json!({ "error": e.to_string() }),
            }
        }

        // What a device can be asked to do beyond its proxy contracts. The configurator renders
        // a form from this; a driver panel reads it to know what it may invoke.
        ("GET", "/device/actions") => {
            let Some(device) = param("device").and_then(|d| d.parse::<u32>().ok()) else {
                return json!({ "error": "device is required" });
            };
            let rt = rt.lock();
            if rt.manifest_of(device).is_none() {
                return json!({ "error": format!("no driver for device {device}") });
            }
            // Resolved for this device, not the driver's whole list — see `actions_for`.
            json!({ "actions": rt.actions_for(device) })
        }

        // The panes this device's driver ships, for the tab strip.
        //
        // Resolved per device, not per driver: one adapter manifest covers the process and every
        // radio behind it, and a strip built from the driver's whole list would offer a Zigbee
        // coordinator the converters table and the adapter a pairing button with no radio behind
        // it. See `Manifest::tab`.
        ("GET", "/device/tabs") => {
            let Some(device) = param("device").and_then(|d| d.parse::<u32>().ok()) else {
                return json!({ "error": "device is required" });
            };
            let rt = rt.lock();
            json!({ "tabs": rt.tabs_for(device) })
        }

        // One declared pane, with its values filled in.
        //
        // Resolved on the controller rather than in the browser: the little path language behind
        // `state.` / `property.` / `detail.` has one implementation with tests behind it, and
        // what comes back is drawing instructions — labels and values, rows and columns — so a
        // screen reading this interprets nothing.
        ("GET", "/device/pane") => {
            let (Some(device), Some(tab)) = (
                param("device").and_then(|d| d.parse::<u32>().ok()),
                param("tab"),
            ) else {
                return json!({ "error": "device and tab are required" });
            };
            match rt.lock().pane_for(device, &tab) {
                Some(pane) => pane,
                None => json!({ "error": format!("no pane `{tab}` on device {device}") }),
            }
        }

        // Does this house hold the device with this hardware address?
        //
        // Asked by devices about themselves, not by the configurator about them. A screen or a
        // voice speaker that finds several controllers — normal while developing, and normal in a
        // block of flats — has to attach to the one whose project contains it rather than to
        // whichever answered mDNS first. The MAC is the key because it is the one identifier that
        // survives a reflash and travels with the hardware rather than with the card.
        //
        // The binding lives here, in the project, and deliberately not on the device. Move this
        // database to a different controller and its devices follow it, with nothing on them to go
        // stale and nothing to re-pair. That is the whole reason this is a question asked of core
        // rather than an answer remembered on a Pi.
        //
        // Narrow on purpose. A screen used to answer this by fetching `/project` — every room,
        // device and property in the house — and grepping it for its own address. This returns
        // what the asker already knew, plus whether it is here. That is a smaller answer to give
        // an unauthenticated caller, which today is every caller: nothing on this API is
        // authenticated, so `/project` is already readable by anything on the network. Narrowing
        // what a device needs does not fix that, and is not meant to.
        ("GET", "/device") => {
            let Some(mac) = param("mac") else {
                return json!({ "error": "mac is required" });
            };
            let mac = mac.trim();
            let rt = rt.lock();
            // `resolved_properties`, not `properties`: a device behind a bridge inherits the
            // bridge's, and the MAC can legitimately arrive that way.
            let found = rt.project.devices.iter().find(|d| {
                rt.project
                    .resolved_properties(d.id)
                    .get("MAC")
                    .and_then(Value::as_str)
                    .is_some_and(|m| m.trim().eq_ignore_ascii_case(mac))
            });
            match found {
                Some(d) => json!({ "found": true, "device": d.id, "name": d.name }),
                None => json!({ "found": false }),
            }
        }

        // The wiring of one device: the control connections its driver needs, the signal
        // endpoints it has, what each is joined to, and what else it *could* be joined to.
        //
        // Assembled here rather than in the configurator because only core holds the manifests
        // — the browser can see devices and bindings, but not that this driver declares two
        // relays and eight HDMI inputs, nor which provider proxies satisfy them.
        ("GET", "/device/connections") => {
            let Some(device) = param("device").and_then(|d| d.parse::<u32>().ok()) else {
                return json!({ "error": "device is required" });
            };
            let rt = rt.lock();
            let Some(manifest) = rt.manifest_of(device) else {
                return json!({ "error": format!("no driver for device {device}") });
            };
            let name_of = |d: u32| {
                rt.project
                    .device(d)
                    .map(|x| x.name.clone())
                    .unwrap_or_else(|| format!("device {d}"))
            };

            let control: Vec<Value> = manifest
                .control
                .iter()
                // A connection nothing in a house can be plugged into is not a connection to
                // offer. `network` is the case: a bridge reaches its hardware over the LAN, and
                // there is no device in the project that provides a network the way an IR blaster
                // provides an emitter port — `provider_proxy` says so by answering nothing. Drawn
                // anyway it was a row with an empty menu and no way to fill it, which is what put
                // a Connections tab on Zigbee Core and on the Hue bridge: two devices with
                // nothing to wire, and a pane that could not say so.
                .filter(|c| c.kind.provider_proxy().is_some())
                .map(|c| {
                    let want = c.kind.provider_proxy();
                    // Every binding of the right provider proxy, anywhere in the house — an
                    // iTach in the rack drives a projector in the cinema, and which box the
                    // port is on is the installer's business, not a filter.
                    let options: Vec<Value> = rt
                        .project
                        .bindings
                        .iter()
                        .filter(|b| want.is_some_and(|w| b.proxy_type == w) && b.device != device)
                        .map(|b| {
                            json!({
                                "binding": b.id,
                                "name": b.name,
                                "device": b.device,
                                "device_name": name_of(b.device),
                            })
                        })
                        .collect();
                    json!({
                        "id": c.id,
                        "kind": want,
                        "name": c.name,
                        "required": c.required,
                        "to": rt.project.control_target(device, c.id),
                        "options": options,
                    })
                })
                .collect();

            // A cable joins a provider to a consumer of the same class. Both ends are listed
            // from this device's point of view: `links` is what is already plugged in.
            let signal: Vec<Value> = rt
                .connections_of(device)
                .iter()
                .map(|c| {
                    let is_provider = c.dir == driver_sdk::manifest::Direction::Provider;
                    let links: Vec<Value> = rt
                        .project
                        .signal_links
                        .iter()
                        .filter(|l| {
                            if is_provider {
                                l.from_device == device && l.from_connection == c.id
                            } else {
                                l.to_device == device && l.to_connection == c.id
                            }
                        })
                        .map(|l| {
                            let (d, id) = if is_provider {
                                (l.to_device, l.to_connection)
                            } else {
                                (l.from_device, l.from_connection)
                            };
                            json!({
                                "device": d, "connection": id, "device_name": name_of(d),
                                "name": rt.connections_of(d).iter().find(|x| x.id == id)
                                    .map(|x| x.name.clone())
                                    .unwrap_or_default(),
                            })
                        })
                        .collect();

                    let options: Vec<Value> = rt
                        .project
                        .devices
                        .iter()
                        .filter(|d| d.id != device)
                        .flat_map(|d| {
                            let far = rt.connections_of(d.id);
                            std::iter::once(far).flat_map(move |m| {
                                m.iter()
                                    .filter(move |x| {
                                        x.class == c.class
                                            && (x.dir == driver_sdk::manifest::Direction::Provider)
                                                != is_provider
                                    })
                                    .map(move |x| {
                                        json!({
                                            "device": d.id, "connection": x.id,
                                            "device_name": d.name, "name": x.name,
                                        })
                                    })
                            })
                        })
                        .collect();

                    json!({
                        "id": c.id,
                        "dir": if is_provider { "provider" } else { "consumer" },
                        "class": c.class,
                        "name": c.name,
                        "links": links,
                        "options": options,
                    })
                })
                .collect();

            json!({ "control": control, "signal": signal })
        }

        // The whole house's wiring in one answer: every device's control needs and signal
        // endpoints, and every line already drawn between them.
        //
        // The graph is the point — drawing it one device at a time would be a request per box
        // and a picture that arrives in pieces. Names and rooms are left out deliberately: the
        // configurator already holds those from `/project`, and repeating them here would be a
        // second copy to disagree with the first.
        ("GET", "/connections") => {
            let rt = rt.lock();
            let devices: Vec<Value> = rt
                .project
                .devices
                .iter()
                .filter_map(|d| {
                    let m = rt.manifest_of(d.id)?;
                    let signal = rt.connections_of(d.id);
                    if m.control.is_empty() && signal.is_empty() {
                        return None;
                    }
                    Some(json!({
                        "device": d.id,
                        // Only what somebody has to wire. A dialled connection is core's own
                        // socket and has no port on a rack to be patched to, so putting it on
                        // this canvas would draw a plug with nowhere to go.
                        "control": m.control.iter().filter_map(|c| Some(json!({
                            "id": c.id,
                            "kind": c.kind.provider_proxy()?,
                            "name": c.name,
                            "required": c.required,
                        }))).collect::<Vec<_>>(),
                        "signal": signal.iter().map(|c| json!({
                            "id": c.id,
                            "dir": if c.dir == driver_sdk::manifest::Direction::Provider {
                                "provider"
                            } else {
                                "consumer"
                            },
                            "class": c.class,
                            "name": c.name,
                        })).collect::<Vec<_>>(),
                    }))
                })
                .collect();

            json!({
                "devices": devices,
                "control_links": rt.project.control_links,
                "signal_links": rt.project.signal_links,
                "layout": rt.project.wiring_layout,
            })
        }

        // What a room can be asked to do. Served rather than written down twice — see
        // `Runtime::COMMANDS`.
        ("GET", "/room/commands") => {
            let rt = rt.lock();
            json!({
                "commands": crate::runtime::Runtime::COMMANDS.iter()
                    .map(|(name, title, args)| json!({
                        "name": name, "title": title, "args": args,
                    }))
                    .collect::<Vec<_>>(),
                // Every scene, so "which one" is a list rather than a typed name.
                "scenes": rt.project.scenes.iter().map(|s| json!({
                    "id": s.id, "key": s.key, "title": s.title, "rooms": s.rooms,
                })).collect::<Vec<_>>(),
            })
        }

        // Where the boxes sit. Saved into the project because the arrangement is part of the
        // drawing — see `Project::wiring_layout`.
        ("POST", "/connections/layout") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let Some(spots) = req.get("layout").and_then(Value::as_object) else {
                return json!({ "error": "layout is required" });
            };
            let mut rt = rt.lock();
            for (device, spot) in spots {
                let (Ok(device), Some(x), Some(y)) = (
                    device.parse::<u32>(),
                    spot.get("x").and_then(Value::as_f64),
                    spot.get("y").and_then(Value::as_f64),
                ) else {
                    return json!({ "error": "each entry is a device id and an {x, y}" });
                };
                // A position for a device that is gone would be saved for ever and restored
                // onto nothing.
                if rt.project.device(device).is_none() {
                    continue;
                }
                if !x.is_finite() || !y.is_finite() {
                    return json!({ "error": "x and y have to be numbers" });
                }
                rt.project
                    .wiring_layout
                    .insert(device, crate::house::project::Spot { x, y });
            }
            json!({ "ok": true })
        }

        // Join a control connection to a provider binding, or `to: null` to unplug it.
        ("POST", "/device/wire") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let (Some(device), Some(control)) = (
                req.get("device").and_then(Value::as_u64),
                req.get("control").and_then(Value::as_u64),
            ) else {
                return json!({ "error": "device and control are both required" });
            };
            let (device, control) = (device as u32, control as u32);
            let mut rt = rt.lock();
            // Unplugging first either way: rewiring a control that is already joined is one
            // intention, and `link_control` refuses a second link rather than replacing one.
            rt.project
                .control_links
                .retain(|l| !(l.device == device && l.control == control));
            match req.get("to").and_then(Value::as_u64) {
                None => json!({ "ok": true }),
                Some(to) => match rt.wire(device, control, to as u32) {
                    Ok(()) => json!({ "ok": true }),
                    Err(e) => json!({ "error": e }),
                },
            }
        }

        // Draw or erase one cable. Provider end first, the way the signal travels.
        ("POST", "/device/signal") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let field = |k: &str| req.get(k).and_then(Value::as_u64).map(|v| v as u32);
            let (Some(from_device), Some(from_connection), Some(to_device), Some(to_connection)) = (
                field("from_device"),
                field("from_connection"),
                field("to_device"),
                field("to_connection"),
            ) else {
                return json!({
                    "error": "from_device, from_connection, to_device and to_connection are \
                              all required",
                });
            };
            let link = crate::house::project::SignalLink {
                from_device,
                from_connection,
                to_device,
                to_connection,
            };
            let mut rt = rt.lock();

            if req.get("remove").and_then(Value::as_bool) == Some(true) {
                rt.project.signal_links.retain(|l| *l != link);
                return json!({ "ok": true });
            }

            // The class check is the whole point of typing the endpoints: an HDMI output into
            // a speaker terminal is a mistake the drawing should refuse, not one the room
            // discovers on the evening it is used.
            let end = |device: u32, id: u32| {
                rt.manifest_of(device).and_then(|_| {
                    rt.connections_of(device)
                        .iter()
                        .find(|c| c.id == id)
                        .cloned()
                })
            };
            let (Some(from), Some(to)) = (
                end(from_device, from_connection),
                end(to_device, to_connection),
            ) else {
                return json!({ "error": "one end of that cable does not exist" });
            };
            if from.dir != driver_sdk::manifest::Direction::Provider
                || to.dir != driver_sdk::manifest::Direction::Consumer
            {
                return json!({ "error": "a cable runs from an output to an input" });
            }
            if from.class != to.class {
                return json!({
                    "error": format!("{} does not plug into {}", from.class, to.class),
                });
            }
            rt.project.link_signal(link);
            json!({ "ok": true })
        }

        ("POST", "/drivers/upload") => {
            let proxies = { rt.lock().proxies.clone() };
            let pkg = match crate::driver::Package::read(std::io::Cursor::new(body), &proxies) {
                Ok(p) => p,
                Err(e) => return json!({ "error": format!("{e:#}") }),
            };

            let name = format!(
                "{}-{}.junodrv",
                pkg.manifest.driver.id, pkg.manifest.driver.version
            );
            let mut rt = rt.lock();
            let dir = rt.driver_dir();
            if let Err(e) = std::fs::create_dir_all(&dir) {
                return json!({ "error": format!("creating {}: {e}", dir.display()) });
            }
            let path = dir.join(&name);
            if let Err(e) = std::fs::write(&path, body) {
                return json!({ "error": format!("writing {}: {e}", path.display()) });
            }
            match rt.install_package(&path, "sideloaded") {
                Ok(id) => json!({
                    "ok": true, "driver_id": id, "file": name,
                    // Every driver the package carried — a Hue bulb arrives with its bridge.
                    "installed": std::iter::once(pkg.manifest.driver.id.clone())
                        .chain(pkg.extra.iter().map(|m| m.driver.id.clone()))
                        .collect::<Vec<_>>(),
                }),
                Err(e) => {
                    // It validated but would not load — a platform mismatch, most likely.
                    // Leaving it on disk would mean it failing again at every restart.
                    let _ = std::fs::remove_file(&path);
                    json!({ "error": format!("{e:#}") })
                }
            }
        }

        // What a `.junodrv` contains, without installing it. What the drop prompt reads.
        ("POST", "/drivers/inspect") => {
            let proxies = { rt.lock().proxies.clone() };
            match crate::driver::Package::read(std::io::Cursor::new(body), &proxies) {
                Ok(pkg) => {
                    let rt = rt.lock();
                    json!({
                        "ok": true,
                        "name": pkg.manifest.driver.name,
                        "version": pkg.manifest.driver.version,
                        "manufacturer": pkg.manifest.driver.manufacturer,
                        "drivers": std::iter::once(&pkg.manifest).chain(pkg.extra.iter())
                            .map(|m| json!({
                                "driver_id": m.driver.id,
                                "name": m.driver.name,
                                "proxies": m.proxy.iter().map(|p| p.ty.clone()).collect::<Vec<_>>(),
                                "replaces": rt.driver_loaded(&m.driver.id),
                            }))
                            .collect::<Vec<_>>(),
                        "size": body.len(),
                    })
                }
                Err(e) => json!({ "error": format!("{e:#}") }),
            }
        }

        ("POST", "/drivers/install") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let Some(path) = req.get("path").and_then(Value::as_str) else {
                return json!({ "error": "path is required" });
            };
            let origin = req
                .get("origin")
                .and_then(Value::as_str)
                .unwrap_or("sideloaded");
            let mut rt = rt.lock();
            match rt.install_package(std::path::Path::new(path), origin) {
                Ok(id) => json!({ "ok": true, "driver_id": id }),
                Err(e) => json!({ "error": format!("{e:#}") }),
            }
        }

        ("POST", "/drivers/remove") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let Some(id) = req.get("driver_id").and_then(Value::as_str) else {
                return json!({ "error": "driver_id is required" });
            };
            let mut rt = rt.lock();
            // What is about to go, read before it goes: one package is a whole product line,
            // and anything declaring the named driver as its parent goes with it — see
            // `Runtime::removal_set`. The configurator names them in the confirmation, because
            // "Remove Philips Hue Bridge?" that quietly also removes the lights is a dialog
            // that lied.
            let going = rt.removal_set(id);
            match rt.remove_driver(id) {
                Ok(()) => {
                    drop(rt);
                    github::removed(store, &going);
                    json!({ "ok": true, "removed": going })
                }
                Err(e) => json!({ "error": e }),
            }
        }

        // Put a simulated device where it would be if the hardware existed: trip a motion sensor,
        // open a door contact, set a temperature.
        //
        // Only explicitly-labelled simulations. It goes in the same door a driver's own socket
        // traffic does, so a hand-tripped sensor validates, journals and fires rules exactly as
        // the real thing would. Real hardware is refused below regardless of what the UI sends.
        ("POST", "/dev/set") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let (Some(binding), Some(key)) = (
                req.get("binding").and_then(Value::as_u64),
                req.get("key").and_then(Value::as_str),
            ) else {
                return json!({ "error": "binding and key are both required" });
            };
            let value = req.get("value").cloned().unwrap_or(Value::Null);

            let mut rt = rt.lock();
            let Some(b) = rt.project.binding(binding as u32) else {
                return json!({ "error": format!("no binding {binding}") });
            };
            let device = b.device;
            // A real driver would be handed a note it has never heard of. Refusing is cheaper
            // than finding out what each one does with it.
            if !rt.testing_mode()
                && !rt
                    .project
                    .device(device)
                    .is_some_and(|d| d.simulation.is_some() || d.driver_id.starts_with("dummy."))
            {
                return json!({ "error": "only a simulated device can be set by hand" });
            }
            let params = req.get("params").cloned();
            let result = rt.as_caused_by(crate::runtime::Cause::Device, |rt| {
                rt.simulate_report(binding as u32, key, value, params)
            });
            match result {
                Ok(events) => {
                    let fired = rt.fire(&events);
                    json!({
                        "ok": true,
                        "events": events,
                        "fired": fired.len(),
                    })
                }
                Err(e) => json!({ "error": e.to_string() }),
            }
        }

        // The whole house as one file — see [`crate::house::bundle`]. This carries live credentials,
        // so it is exactly as sensitive as the controller, and the same LAN-only assumption
        // that lets everything else here go unauthenticated applies to it.

        // Replace this controller's project with an exported one.
        // Takes an archive or a bare project.json — every export before archives existed was
        // one, and refusing to read your own backups is not an upgrade.
        // What the house looks like. Small, and it changes only when somebody draws, so it is
        // its own request rather than a passenger on `/snapshot` — which is polled once a
        // second and would otherwise carry the whole plan around forever.
        ("GET", "/floorplan") => {
            let rt = rt.lock();
            serde_json::to_value(&rt.project.floorplan)
                .unwrap_or_else(|e| json!({ "error": e.to_string() }))
        }

        // Replace the plan. Whole-document, not a patch: a floorplan is edited by one person
        // at a drawing board, and "move this wall 20cm" is a diff nobody needs to express
        // over HTTP when the entire thing is a few kilobytes.
        ("PUT", "/floorplan") => {
            let plan = match serde_json::from_slice::<crate::floorplan::Floorplan>(body) {
                Ok(p) => p,
                Err(e) => return json!({ "error": format!("that is not a floorplan: {e}") }),
            };
            let problems = plan.check();
            if !problems.is_empty() {
                // Refused whole. Storing the drawable half of a plan would leave the house
                // with a drawing nobody drew.
                return json!({ "error": "the plan is not drawable", "problems": problems });
            }
            let mut rt = rt.lock();
            let known: Vec<u32> = rt.project.rooms.iter().map(|r| r.id).collect();
            let mut plan = plan;
            // A shape claiming to be a room that does not exist would be drawn live and
            // never filled in. Unlink it and say so rather than refusing the drawing.
            let mut orphans = Vec::new();
            for shape in plan.storeys.iter_mut().flat_map(|s| &mut s.rooms) {
                if let Some(id) = shape.room_id
                    && !known.contains(&id)
                {
                    orphans.push(id);
                    shape.room_id = None;
                }
            }
            plan.placement.rooms.retain(|id, _| known.contains(id));
            rt.project.floorplan = plan;
            json!({ "ok": true, "unlinked": orphans })
        }

        // Keep a scan or a photograph of a paper plan for the drawing board to trace over.
        //
        // Raw bytes, the shape `/drivers/upload` already uses. It deliberately does **not** write
        // `plan.underlay`: where the picture sits on the canvas is a plan edit and rides the
        // ordinary `PUT /floorplan`, so dropping an image and then abandoning the tab leaves the
        // drawing exactly as it was rather than as a plan pointing at a calibration nobody made.
        ("POST", "/floorplan/underlay") => {
            let Some(store) = store else {
                return json!({
                    "error": "this controller is running without a store, so there is nowhere to \
                              keep a scan"
                });
            };
            // Capped here rather than by lowering `MAX_BODY`, which is 128 MB, global, and shared
            // with driver packages and bundled exports. The number lives beside `save_underlay`
            // because the archive reader has to refuse the same size and two copies would drift.
            use crate::house::store::Store;
            if body.len() > Store::MAX_UNDERLAY {
                return json!({
                    "error": format!(
                        "that scan is {:.1} MB and the limit is 8 MB. Export the page at a lower \
                         resolution — a plan is traced from its lines, not its detail.",
                        body.len() as f64 / (1024.0 * 1024.0),
                    )
                });
            }
            match store.lock().save_underlay(body) {
                // The sniffed type, never the claimed one, and the caller is told which so that a
                // JPEG uploaded as a PNG is visibly the same picture rather than a silent success.
                Ok(mime) => json!({ "ok": true, "bytes": body.len(), "mime": mime }),
                // `save_underlay` already names what is accepted; this adds only the half it
                // cannot know, which is what to do about it.
                Err(e) => json!({
                    "error": format!("{e:#} — export the page as one, which every CAD and BIM \
                                      tool can do."),
                }),
            }
        }

        // The picture drawn behind a room. Raw bytes, sniffed rather than believed — see
        // `Store::save_room_background`, which is also where the size cap is explained.
        //
        // A room's own photograph rather than one picture for the house: what makes a room screen
        // feel like that room is the room, and a house that had one image would have somebody
        // else's kitchen behind the bedroom.
        ("POST", "/room/background") => {
            let Some(store) = store else {
                return json!({
                    "error": "this controller is running without a store, so there is nowhere to \
                              keep a picture"
                });
            };
            let Some(room) = param("room").and_then(|r| r.parse::<u32>().ok()) else {
                return json!({ "error": "room is required" });
            };
            if rt.lock().project.room(room).is_none() {
                return json!({ "error": format!("no room {room}") });
            }
            use crate::house::store::Store;
            if body.len() > Store::MAX_BACKGROUND {
                return json!({
                    "error": format!(
                        "that picture is {:.1} MB and the limit is 4 MB. It is drawn behind text \
                         at a couple of metres, so a photograph off a phone at its normal size is \
                         already more detail than the screen can show.",
                        body.len() as f64 / (1024.0 * 1024.0),
                    )
                });
            }
            // The store's lock released before the runtime's is taken, which is the order every
            // other route holds them in.
            let saved = store.lock().save_room_background(room, body);
            match saved {
                Ok(mime) => {
                    bump_background(rt, room);
                    json!({ "ok": true, "bytes": body.len(), "mime": mime })
                }
                Err(e) => json!({ "error": format!("{e:#}") }),
            }
        }

        ("DELETE", "/room/background") => {
            let Some(room) = param("room").and_then(|r| r.parse::<u32>().ok()) else {
                return json!({ "error": "room is required" });
            };
            match store {
                None => json!({ "ok": true }),
                Some(store) => {
                    let cleared = store.lock().clear_room_background(room);
                    match cleared {
                        Ok(()) => {
                            bump_background(rt, room);
                            json!({ "ok": true })
                        }
                        Err(e) => json!({ "error": format!("{e:#}") }),
                    }
                }
            }
        }

        // Throw the scan away once the walls are traced. The plan's own `underlay` goes with the
        // next `PUT`, from whatever is drawing; this is the half that stops an eight-megabyte
        // drafting aid riding in every export from here to the end of the house.
        ("DELETE", "/floorplan/underlay") => match store {
            None => json!({ "ok": true }),
            Some(store) => match store.lock().clear_underlay() {
                Ok(()) => json!({ "ok": true }),
                Err(e) => json!({ "error": format!("{e:#}") }),
            },
        },
        // The editable spatial document used by the configurator, resident visualization,
        // automation simulation and AI context. It is not coerced into the legacy floorplan:
        // that representation cannot preserve arbitrary boundaries, floor rotation, linked
        // connectors or light coverage.
        ("GET", "/world-model") => {
            let rt = rt.lock();
            let mut model = rt.project.world.clone();
            model
                .placements
                .retain(|binding, _| !rt.project.is_group_binding(*binding));
            serde_json::to_value(model).unwrap_or_else(|e| json!({ "error": e.to_string() }))
        }

        // The document is already portable JSON; this explicit alias lets a configurator offer
        // export without teaching it whether the controller chose a file or a database.
        ("GET", "/world-model/export") => {
            let rt = rt.lock();
            let mut model = rt.project.world.clone();
            model
                .placements
                .retain(|binding, _| !rt.project.is_group_binding(*binding));
            serde_json::to_value(model).unwrap_or_else(|e| json!({ "error": e.to_string() }))
        }

        ("PUT", "/world-model") => {
            let model = match serde_json::from_slice::<crate::world::WorldModel>(body) {
                Ok(model) => model,
                Err(e) => return json!({ "error": format!("that is not a world model: {e}") }),
            };
            let problems = model.check();
            if !problems.is_empty() {
                return json!({ "error": "the world model is not drawable", "problems": problems });
            }
            let mut rt = rt.lock();
            let known: std::collections::BTreeSet<u32> = rt
                .project
                .bindings
                .iter()
                .filter(|binding| !rt.project.is_group_binding(binding.id))
                .map(|binding| binding.id)
                .collect();
            let contacts: std::collections::BTreeSet<u32> = rt
                .project
                .bindings
                .iter()
                .filter(|binding| binding.proxy_type == "contact")
                .map(|binding| binding.id)
                .collect();
            let mut model = model;
            let unplaced: Vec<u32> = model
                .placements
                .keys()
                .copied()
                .filter(|binding| !known.contains(binding))
                .collect();
            model
                .placements
                .retain(|binding, _| known.contains(binding));
            let mut unattached = Vec::new();
            for floor in &mut model.floors {
                for boundary in &mut floor.boundaries {
                    for opening in &mut boundary.openings {
                        if opening
                            .contact_binding
                            .is_some_and(|binding| !contacts.contains(&binding))
                        {
                            unattached.extend(opening.contact_binding.take());
                        }
                    }
                }
            }
            rt.project.world = model;
            json!({ "ok": true, "unplaced": unplaced, "unattached": unattached })
        }

        ("POST", "/world-model/import") => {
            let Ok(value) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let (mut model, mut report) = match crate::world::import_value(value) {
                Ok(model) => model,
                Err(error) => return json!({ "error": error }),
            };
            let problems = model.check();
            if !problems.is_empty() {
                return json!({ "error": "the imported model is not drawable", "problems": problems });
            }
            let mut rt = rt.lock();
            let placeable: std::collections::BTreeSet<u32> = rt
                .project
                .bindings
                .iter()
                .filter(|binding| !rt.project.is_group_binding(binding.id))
                .map(|binding| binding.id)
                .collect();
            let ignored_groups = model
                .placements
                .keys()
                .filter(|binding| !placeable.contains(binding))
                .count();
            model
                .placements
                .retain(|binding, _| placeable.contains(binding));
            if ignored_groups > 0 {
                report.push(format!(
                    "Ignored {ignored_groups} logical or unknown device placement(s); light groups use their member lights' placements."
                ));
            }
            let contacts: std::collections::BTreeSet<u32> = rt
                .project
                .bindings
                .iter()
                .filter(|binding| binding.proxy_type == "contact")
                .map(|binding| binding.id)
                .collect();
            let mut unattached = 0usize;
            for floor in &mut model.floors {
                for boundary in &mut floor.boundaries {
                    for opening in &mut boundary.openings {
                        if opening
                            .contact_binding
                            .is_some_and(|binding| !contacts.contains(&binding))
                        {
                            opening.contact_binding = None;
                            unattached += 1;
                        }
                    }
                }
            }
            if unattached > 0 {
                report.push(format!("Ignored {unattached} contact attachment(s) that are not contact inputs in this project."));
            }
            rt.project.world = model;
            json!({ "ok": true, "report": report })
        }

        ("POST", "/import") => {
            let mut rt = rt.lock();
            let into = rt.driver_dir();
            let held = store.map(|s| s.lock());
            match rt.import_archive(body, &into, held.as_deref()) {
                Ok((problems, installed)) => json!({
                    "ok": true,
                    "rooms": rt.project.rooms.len(),
                    "devices": rt.project.devices.len(),
                    // Drivers the project needs and this controller has not got. Those devices
                    // are still imported — their credentials are the point of the file — so
                    // this is something to act on, not a failure.
                    "problems": problems,
                    // Drivers the archive carried and this controller now has.
                    "installed": installed,
                }),
                Err(e) => json!({ "error": e.to_string() }),
            }
        }

        // Attach a device to a bridge, or move it to a different one.
        ("POST", "/device/parent") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let (Some(device), Some(parent)) = (
                req.get("device").and_then(Value::as_u64),
                req.get("parent").and_then(Value::as_u64),
            ) else {
                return json!({ "error": "device and parent are both required" });
            };
            let mut rt = rt.lock();
            match rt.set_parent(device as u32, parent as u32) {
                Ok(()) => json!({ "ok": true }),
                Err(e) => json!({ "error": e }),
            }
        }

        // Move a device's bindings into a room.
        ("POST", "/device/room") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let (Some(device), Some(room_q)) = (
                req.get("device").and_then(Value::as_u64),
                req.get("room").and_then(Value::as_str),
            ) else {
                return json!({ "error": "device and room are both required" });
            };
            let mut rt = rt.lock();
            let Ok(room) = ai::resolve_room(&rt.project, room_q) else {
                return json!({ "error": format!("no room matching `{room_q}`") });
            };
            if rt.is_infrastructure(device as u32) {
                return json!({
                    "error": "a bridge serves the whole house, so it does not live in a room \
                              — the devices behind it do",
                });
            }
            let bindings: Vec<u32> = rt
                .project
                .bindings_of(device as u32)
                .map(|b| b.id)
                .collect();
            for r in rt.project.rooms.iter_mut() {
                r.bindings.retain(|b| !bindings.contains(b));
            }
            for b in bindings {
                rt.project.assign(room, b);
            }
            json!({ "ok": true })
        }

        // Make a group and put devices in it. One call rather than create-then-add-each,
        // because a group with nothing in it is not a thing anybody wants to have made — and a
        // half-built one left behind by a failed second request is worse.
        ("POST", "/group") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let name = req
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("Group")
                .to_string();
            let members: Vec<u32> = req
                .get("members")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_u64)
                        .map(|d| d as u32)
                        .collect()
                })
                .unwrap_or_default();
            if members.is_empty() {
                return json!({ "error": "a group needs at least one device in it" });
            }

            let mut rt = rt.lock();
            // The group lands where its members already are, so it does not arrive unplaced in
            // a house where everything else has a room.
            let room = members.iter().find_map(|m| {
                rt.project
                    .bindings_of(*m)
                    .find_map(|b| rt.project.room_of(b.id))
            });

            let group = match rt.add_device(crate::group::DRIVER_ID, &name) {
                Ok(d) => d,
                Err(e) => return json!({ "error": e }),
            };

            let mut problems = Vec::new();
            for m in &members {
                if let Err(e) = rt.set_group(*m, Some(group)) {
                    problems.push(format!("{m}: {e}"));
                }
            }
            // Every member refused means there is no group worth keeping — say so and leave
            // nothing behind, rather than a named device controlling nothing.
            if problems.len() == members.len() {
                rt.forget_device(group);
                return json!({ "error": problems.join("; ") });
            }

            if let Some(room) = room {
                let bindings: Vec<u32> = rt.project.bindings_of(group).map(|b| b.id).collect();
                for b in bindings {
                    rt.project.assign(room, b);
                }
            }
            rt.recompute_group_contract(group);
            json!({ "ok": problems.is_empty(), "group": group, "problems": problems })
        }

        // Native bridge grouping is an optional acceleration behind an ordinary Juno group.
        // The logical group remains authoritative, so unsupported/mismatched providers retain
        // the same per-member behavior and existing projects require no migration.
        ("GET", "/group/native") => {
            let Some(group) = param("group").and_then(|value| value.parse::<u32>().ok()) else {
                return json!({ "error": "group is required" });
            };
            let mut rt = rt.lock();
            match rt.group_native(group, crate::driver::GroupOperation::Status) {
                Ok((response, _)) => json!({
                    "supported": response.disposition != crate::driver::GroupDisposition::Unsupported,
                    "disposition": response.disposition,
                    "status": response.status,
                    "problem": response.problem,
                }),
                Err(error) => json!({ "error": error }),
            }
        }

        ("POST", "/group/native") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let Some(group) = req.get("group").and_then(Value::as_u64) else {
                return json!({ "error": "group is required" });
            };
            let operation = match req.get("mode").and_then(Value::as_str) {
                Some("existing") => {
                    let Some(resource) = req
                        .get("resource")
                        .or_else(|| req.get("zone"))
                        .and_then(Value::as_str)
                        .filter(|resource| !resource.is_empty())
                    else {
                        return json!({ "error": "resource is required for an existing zone" });
                    };
                    crate::driver::GroupOperation::Link {
                        resource: resource.to_string(),
                    }
                }
                Some("create") => crate::driver::GroupOperation::Create,
                Some("synchronize") | Some("sync") => crate::driver::GroupOperation::Synchronize,
                Some("detach") => crate::driver::GroupOperation::Detach,
                _ => {
                    return json!({
                        "error": "mode must be existing, create, synchronize, or detach"
                    });
                }
            };
            let mut rt = rt.lock();
            match rt.group_native(group as u32, operation) {
                Ok((response, _)) => json!({
                    "ok": matches!(
                        response.disposition,
                        crate::driver::GroupDisposition::Handled
                            | crate::driver::GroupDisposition::Queued
                    ),
                    "disposition": response.disposition,
                    "status": response.status,
                    "problem": response.problem,
                }),
                Err(error) => json!({ "error": error }),
            }
        }

        // Move one device in or out of a group. `group: null` takes it out.
        // Everything one box says it has installed, in its own words and its own order.
        //
        // Not in `/snapshot`. A rack of four Rokus is two hundred channel names, and every screen
        // in the house polls that snapshot every couple of seconds to draw a rail of six. This is
        // asked for once, when somebody opens that box's apps, which is the only time it matters.
        //
        // `i` is a position in the device's own list, which is what `/artwork?binding=..&i=..`
        // takes — so a tile here is drawn with that box's artwork rather than the catalog's. That
        // is the point of opening it: the Roku's Netflix, as the Roku draws it.
        ("GET", "/player/apps") => {
            let Some(binding) = param("binding").and_then(|b| b.parse::<u32>().ok()) else {
                return json!({ "error": "binding is required" });
            };
            let rt = rt.lock();
            let Some(player) = rt.project.binding(binding) else {
                return json!({ "error": format!("no binding {binding}") });
            };
            let icons = rt
                .state_of(binding)
                .and_then(|s| s.get("app_icons").cloned())
                .unwrap_or(Value::Null);
            let has_icon = |i: usize| {
                icons
                    .as_array()
                    .and_then(|a| a.get(i))
                    .and_then(Value::as_str)
                    .is_some_and(|u| !u.trim().is_empty())
            };
            json!({
                "binding": binding,
                "name": player.name,
                "apps": rt.reported_apps(binding).into_iter().enumerate()
                    .map(|(i, name)| json!({ "name": name, "i": i, "icon": has_icon(i) }))
                    .collect::<Vec<_>>(),
            })
        }

        // Every service the catalog knows, for the screens somebody builds a shelf on.
        //
        // The catalog is compiled in and fetched daily, so nothing else has it: a picker that had
        // to discover the world's streaming services would either ship its own copy of this list
        // or offer a text box. `icon` says whether `/artwork?app=<slug>` will answer, so a grid
        // can lay out its fallbacks without thirty requests that 404.
        //
        // `room` says which shelf is being edited, and comes back as `selected` — one round trip
        // rather than two, because a picker that draws before it knows what is already chosen
        // shows every tile unselected and then flickers.
        //
        // `room` also answers `playable`: what that room's boxes could actually open. A picker
        // that offers what the room would silently drop is a picker that teaches people the
        // feature is broken.
        ("GET", "/apps/catalog") => {
            let rt = rt.lock();
            let catalog = rt.app_catalog();
            let apps: Vec<Value> = catalog
                .iter()
                .map(|app| {
                    json!({
                        "slug": app.slug,
                        "name": app.name,
                        // What a search box has to match on. "prime" finding Prime Video is the
                        // difference between a picker somebody uses and one they scroll.
                        "aliases": app.aliases,
                        "icon": catalog.icon(&app.slug).is_some(),
                    })
                })
                .collect();

            let room = param("room").and_then(|r| r.parse::<u32>().ok());
            let selected: Option<Vec<String>> = room.and_then(|room| rt.shelved_apps(room));
            let playable: Option<Vec<String>> = room.map(|room| {
                rt.room_playable(room)
                    .into_iter()
                    .filter_map(|app| app.slug)
                    .collect()
            });

            json!({ "apps": apps, "selected": selected, "playable": playable })
        }

        // Every room's shelf, including the empty ones and the rooms that have none — which
        // `/snapshot`'s `apps` cannot say, because that is what a room can *play* and drops a
        // shelved app no box in the room can reach. An editor has to be able to show the thing
        // it is editing.
        ("GET", "/apps/shelf") => {
            let rt = rt.lock();
            json!({
                "rooms": rt.project.rooms.iter().map(|r| json!({
                    "room": r.id,
                    "title": r.title,
                    // `null` is a room nobody has curated, which offers everything its players
                    // can do. An empty list is a shelf somebody emptied, which offers nothing.
                    "shelf": rt.shelved_apps(r.id),
                })).collect::<Vec<_>>(),
            })
        }

        // Put one app on, or take it off, several rooms at once — see `Runtime::shelve`.
        //
        // `rooms` omitted means every room in the house, which is the common edit: a new
        // subscription belongs everywhere there is a screen, and the two rooms it should not be
        // in are a second call rather than a different model.
        ("POST", "/apps/shelf") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let Some(app) = req.get("app").and_then(Value::as_str).map(str::trim) else {
                return json!({ "error": "app is required" });
            };
            if app.is_empty() {
                return json!({ "error": "app is required" });
            }
            let add = match req.get("action").and_then(Value::as_str).unwrap_or("add") {
                "add" => true,
                "remove" => false,
                other => {
                    return json!({ "error": format!("action is add or remove, not `{other}`") });
                }
            };

            let mut rt = rt.lock();
            let rooms: Vec<u32> = match req.get("rooms").and_then(Value::as_array) {
                None => rt.project.rooms.iter().map(|r| r.id).collect(),
                Some(named) => {
                    let mut out = Vec::new();
                    for q in named {
                        let Some(q) = q.as_str() else {
                            return json!({ "error": "rooms is a list of room names or ids" });
                        };
                        // A named room that does not exist is a typo, not a decision to skip it —
                        // the same rule `/setup/adopt` applies.
                        match ai::resolve_room(&rt.project, q) {
                            Ok(r) => out.push(r),
                            Err(_) => return json!({ "error": format!("no room matching `{q}`") }),
                        }
                    }
                    out
                }
            };

            let changed = rt.shelve(app, &rooms, add);
            json!({ "ok": true, "changed": changed })
        }

        ("POST", "/device/group") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let Some(device) = req.get("device").and_then(Value::as_u64) else {
                return json!({ "error": "device is required" });
            };
            let group = req.get("group").and_then(Value::as_u64).map(|g| g as u32);
            let mut rt = rt.lock();
            match rt.set_group(device as u32, group) {
                Ok(()) => json!({ "ok": true }),
                Err(e) => json!({ "error": e }),
            }
        }

        // Change one setting on a device. Editing a bridge changes everything behind it,
        // which is the entire reason a bridge is a device rather than a copied field.
        ("POST", "/device/property") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let (Some(device), Some(name)) = (
                req.get("device").and_then(Value::as_u64),
                req.get("name").and_then(Value::as_str),
            ) else {
                return json!({ "error": "device and name are both required" });
            };
            let value = req.get("value").cloned().unwrap_or(Value::Null);

            let mut rt = rt.lock();
            let device = device as u32;
            if rt.project.device(device).is_none() {
                return json!({ "error": format!("no device {device}") });
            }
            rt.set_property(device, name, value);

            // Re-read the device with its new settings rather than making anyone guess
            // whether the change took.
            let affected: Vec<u32> = std::iter::once(device)
                .chain(rt.project.children_of(device).map(|c| c.id))
                .collect();
            for d in affected {
                let _ = rt.bind_device(d);
            }
            json!({ "ok": true })
        }

        // Human meaning for an installed item. Driver properties say how to reach hardware;
        // this says what people call it and what role it has in the room. Keeping the two
        // surfaces separate prevents an authored alias from ever being handed to a driver.
        ("POST", "/device/context") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let Some(id) = req.get("device").and_then(Value::as_u64) else {
                return json!({ "error": "device is required" });
            };
            let mut rt = rt.lock();
            let Some(device) = rt.project.devices.iter_mut().find(|d| d.id == id as u32) else {
                return json!({ "error": format!("no device {id}") });
            };
            if let Some(v) = req.get("aliases").and_then(Value::as_array) {
                let mut aliases: Vec<String> = v
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .collect();
                aliases.sort_by_key(|alias| alias.to_lowercase());
                aliases.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
                device.context.aliases = aliases;
            }
            if let Some(v) = req.get("description").and_then(Value::as_str) {
                device.context.description = v.trim().to_string();
            }
            if let Some(v) = req.get("notes").and_then(Value::as_array) {
                device.context.notes = v
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .collect();
            }
            if let Some(v) = req.get("facts").and_then(Value::as_object) {
                device.context.facts = v
                    .iter()
                    .filter_map(|(key, value)| {
                        let key = key.trim();
                        (!key.is_empty()).then(|| (key.to_string(), value.clone()))
                    })
                    .collect();
            }
            json!({ "ok": true })
        }

        // Room context: what the assistant is told about a room beyond its device list.
        ("POST", "/room/update") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let Some(id) = req.get("room").and_then(Value::as_u64) else {
                return json!({ "error": "room is required" });
            };
            let mut rt = rt.lock();
            let Some(room) = rt.project.rooms.iter_mut().find(|r| r.id == id as u32) else {
                return json!({ "error": format!("no room {id}") });
            };
            let new_title = req.get("title").and_then(Value::as_str);
            if let Some(v) = req.get("floor").and_then(Value::as_str) {
                room.floor = v.to_string();
            }
            // "" puts it back to being read off the name, which is a real choice and not the
            // same as leaving the field out.
            if let Some(v) = req.get("icon").and_then(Value::as_str) {
                room.icon = v.to_string();
            }
            if let Some(v) = req.get("description").and_then(Value::as_str) {
                room.context.description = v.to_string();
            }
            // What this room offers to watch, in the order a screen draws it. An array sets the
            // whole list, because the editor for one *is* a list — reordering and clearing are
            // not expressible one app at a time, which is what `/apps/shelf` is for.
            //
            // An explicit `null` puts the room back on automatic, and is a different thing from
            // `[]`: no shelf offers everything its players can reach, an empty shelf offers
            // nothing. Leaving the key out changes neither.
            match req.get("shelf") {
                Some(Value::Null) => room.shelf = None,
                Some(Value::Array(v)) => {
                    room.shelf = Some(
                        v.iter()
                            .filter_map(Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string)
                            .collect(),
                    );
                }
                _ => {}
            }
            if let Some(v) = req.get("aliases").and_then(Value::as_array) {
                room.aliases = v
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .collect();
            }
            // Rename after a submitted alias list has replaced the old one, so the previous
            // household name is retained even when both fields are edited in one request.
            if let Some(v) = new_title
                && let Err(error) = room.rename(v)
            {
                return json!({ "error": error });
            }
            room.tidy_aliases();
            if let Some(v) = req.get("labels").and_then(Value::as_array) {
                // Lower-cased and de-duplicated: a label is a key, and `Open-Plan` and
                // `open-plan` being two of them is the whole failure mode of free-form tags.
                let mut labels: Vec<String> = v
                    .iter()
                    .filter_map(Value::as_str)
                    .map(|s| s.trim().to_lowercase())
                    .filter(|s| !s.is_empty())
                    .collect();
                labels.sort();
                labels.dedup();
                room.labels = labels;
            }
            if let Some(v) = req.get("notes").and_then(Value::as_array) {
                room.context.notes = v
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .collect();
            }
            // Off the resident room lists, and nowhere else. See `Room::hidden`.
            if let Some(v) = req.get("hidden").and_then(Value::as_bool) {
                room.hidden = v;
            }
            // What the navigators draw for this room, in the order they draw it. Same three-way
            // as `shelf` above and for the same reasons: an array is an arrangement, an explicit
            // `null` puts the room back on automatic, and leaving the key out changes neither.
            match req.get("tiles") {
                Some(Value::Null) => room.tiles = None,
                Some(Value::Array(v)) => {
                    let mut tiles: Vec<String> = v
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                        .collect();
                    // One tile can only be in one place. Two of the same id is a drag that was
                    // dropped twice, and it draws two tiles that do the same thing.
                    let mut seen = std::collections::HashSet::new();
                    tiles.retain(|t| seen.insert(t.clone()));
                    room.tiles = Some(tiles);
                }
                _ => {}
            }
            if let Some(v) = req.get("facts").and_then(Value::as_object) {
                room.context.facts = v
                    .iter()
                    .filter_map(|(key, value)| {
                        let key = key.trim();
                        (!key.is_empty()).then(|| (key.to_string(), value.clone()))
                    })
                    .collect();
            }
            json!({ "ok": true })
        }

        // Hand this room's AV to a system that is not Juno, or take it back.
        //
        // Its own endpoint rather than another field on /room/update, because this one has
        // something to check: pointing a room at a binding that cannot route it would turn
        // every `watch` in that room into a command that goes nowhere, and the moment to say so
        // is now rather than at eight in the evening.
        ("POST", "/room/av_zone") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let Some(id) = req.get("room").and_then(Value::as_u64).map(|r| r as u32) else {
                return json!({ "error": "room is required" });
            };
            // Explicit null gives the room back to the pathfinder.
            let binding = match req.get("binding") {
                None | Some(Value::Null) => None,
                Some(v) => match v.as_u64() {
                    Some(b) => Some(b as u32),
                    None => return json!({ "error": "binding must be a number or null" }),
                },
            };

            let mut rt = rt.lock();
            if let Some(b) = binding {
                match rt.project.binding(b) {
                    None => return json!({ "error": format!("no binding {b}") }),
                    Some(binding) if binding.proxy_type != "av_zone" => {
                        return json!({
                            "error": format!(
                                "binding {b} is a `{}`, and only an `av_zone` can route a room",
                                binding.proxy_type
                            ),
                        });
                    }
                    Some(_) => {}
                }
            }
            let Some(room) = rt.project.rooms.iter_mut().find(|r| r.id == id) else {
                return json!({ "error": format!("no room {id}") });
            };
            room.av_zone = binding;
            json!({ "ok": true, "av_zone": binding })
        }

        // Which device in a room the picture and the sound end at. Inferred when a device is
        // added — see `Runtime::infer_room_endpoints` — and settable here, because a room with two
        // televisions is a choice no rule can make. Explicit null hands it back to inference.
        // The pictures a room wants shown, and where to get each one.
        //
        // Deliberately thin, and deliberately not a delivery mechanism. Core knows two things
        // nobody else does — which apps a room can actually play, and the catalog's artwork for
        // each — so it answers exactly that and stops. How big the image should be, what pixel
        // format the device wants, which of them it already holds, and how bytes get to it are
        // all facts about one device, and they belong to that device's driver.
        //
        // A T2i remote wants 48px RGB565 over a USB frame protocol; a wall panel would want a
        // PNG over HTTP. Neither belongs here, and a core that tried to serve both would be
        // carrying a picture pipeline for every device anybody ever writes.
        ("GET", "/room/images") => {
            let Some(id) = param("room").and_then(|r| r.parse::<u32>().ok()) else {
                return json!({ "error": "room is required" });
            };
            let rt = rt.lock();
            if rt.project.room(id).is_none() {
                return json!({ "error": format!("no room {id}") });
            }
            let catalog = rt.app_catalog();
            let images: Vec<Value> = rt
                .room_apps(id)
                .into_iter()
                .filter_map(|app| {
                    // The slug is the point: it is the same word the device answers with when it
                    // says what it already has, so a driver diffs two lists of the same thing.
                    let slug = app.slug.clone()?;
                    let url = catalog.icon(&app.name)?;
                    Some(json!({
                        "slug": slug,
                        "name": app.name,
                        "url": url,
                        "available": app.available,
                    }))
                })
                .collect();
            // Whether this is a choice or a dump. `room_apps` already returns the shelf when
            // there is one, so the list is right either way — but a screen drawing eight of
            // thirty-three should know it is showing an arbitrary eight of what a television
            // happens to report, not the eight somebody picked. See `Room::shelf`.
            json!({
                "room": id,
                "curated": rt.shelved_apps(id).is_some(),
                "images": images,
            })
        }

        ("POST", "/room/endpoints") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let Some(id) = req.get("room").and_then(Value::as_u64).map(|r| r as u32) else {
                return json!({ "error": "room is required" });
            };
            let pick = |key: &str| -> Result<Option<Option<u32>>, String> {
                match req.get(key) {
                    None => Ok(None),
                    Some(Value::Null) => Ok(Some(None)),
                    Some(v) => match v.as_u64() {
                        Some(b) => Ok(Some(Some(b as u32))),
                        None => Err(format!("{key} must be a number or null")),
                    },
                }
            };
            let (video, audio) = match (pick("video_sink"), pick("audio_sink")) {
                (Ok(v), Ok(a)) => (v, a),
                (Err(e), _) | (_, Err(e)) => return json!({ "error": e }),
            };

            let mut rt = rt.lock();
            // A sink has to be something in that room, or a route would be planned to a device
            // the signal has no way of reaching.
            for candidate in [video, audio].into_iter().flatten().flatten() {
                match rt.project.room(id) {
                    Some(room) if room.bindings.contains(&candidate) => {}
                    Some(_) => {
                        return json!({
                            "error": format!("binding {candidate} is not in this room"),
                        });
                    }
                    None => return json!({ "error": format!("no room {id}") }),
                }
            }
            if let Some(Some(candidate)) = video
                && !rt.is_video_sink(candidate)
            {
                return json!({
                    "error": format!("binding {candidate} is not a video sink"),
                });
            }
            let Some(room) = rt.project.rooms.iter_mut().find(|r| r.id == id) else {
                return json!({ "error": format!("no room {id}") });
            };
            if let Some(v) = video {
                room.video_sink = v;
            }
            if let Some(a) = audio {
                room.audio_sink = a;
            }
            // Anything just cleared is inferred again rather than left blank.
            rt.infer_room_endpoints(id);
            let room = rt.project.room(id);
            json!({
                "ok": true,
                "video_sink": room.and_then(|r| r.video_sink),
                "audio_sink": room.and_then(|r| r.audio_sink),
            })
        }

        // Every source with a resolved path into this room, video and audio, with the exact
        // hops core would switch — see `Runtime::room_source_paths`.
        ("GET", "/room/sources") => {
            let Some(id) = param("room").and_then(|r| r.parse::<u32>().ok()) else {
                return json!({ "error": "room is required" });
            };
            let rt = rt.lock();
            json!({ "sources": rt.room_source_paths(id) })
        }

        // Show or hide one source from a room's own input list — see `Room::hidden_sources`.
        // The wiring is untouched; this only decides whether the room offers it.
        ("POST", "/room/sources") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let Some(id) = req.get("room").and_then(Value::as_u64).map(|r| r as u32) else {
                return json!({ "error": "room is required" });
            };
            let Some(binding) = req.get("binding").and_then(Value::as_u64).map(|b| b as u32)
            else {
                return json!({ "error": "binding is required" });
            };
            let Some(hidden) = req.get("hidden").and_then(Value::as_bool) else {
                return json!({ "error": "hidden is required" });
            };
            let mut rt = rt.lock();
            if !rt.set_source_hidden(id, binding, hidden) {
                return json!({ "error": format!("no room {id}") });
            }
            json!({ "ok": true, "sources": rt.room_source_paths(id) })
        }

        // What is playing, and where. Live state rather than project — see `Runtime::media`.
        ("GET", "/media") => {
            let rt = rt.lock();
            let sessions: Vec<Value> = rt
                .media_sessions()
                .into_iter()
                .map(|s| {
                    let mut v = serde_json::to_value(s).unwrap_or(json!({}));
                    // Room titles beside the ids, because everything drawing this is drawing a
                    // list of rooms and nothing else here would let it name them.
                    if let Some(obj) = v.as_object_mut() {
                        obj.insert(
                            "room_titles".into(),
                            json!(
                                s.rooms
                                    .iter()
                                    .filter_map(|r| rt.project.room(*r).map(|x| x.title.clone()))
                                    .collect::<Vec<_>>()
                            ),
                        );
                    }
                    v
                })
                .collect();
            json!({ "sessions": sessions })
        }

        // Provider-backed search is asynchronous for the same reason driver browse is: the
        // WebSocket result returns as a notification after this request releases the house lock.
        // Repeating the same request collects the token-matched page.
        ("POST", "/media/search") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let surface = surface_of(&req);
            ai::search_media(
                &mut rt.lock(),
                &req,
                &ai::Ctx {
                    room: None,
                    surface,
                    store: None,
                    person: None,
                    evidence: None,
                },
            )
        }

        // Play something, in one room or several together. `rooms` are names or ids, because the
        // callers are a screen holding ids and an assistant holding the word somebody said.
        ("POST", "/media/play") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let mut rt = rt.lock();
            let rooms = match resolve_rooms(&rt, req.get("rooms").or_else(|| req.get("room"))) {
                Ok(rooms) => rooms,
                Err(e) => return json!({ "error": e }),
            };
            let text = |key: &str| {
                req.get(key)
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string()
            };
            let source = crate::house::media::Source {
                url: text("url"),
                title: text("title"),
                artist: text("artist"),
                artwork: text("artwork"),
            };
            match rt.media_play(&rooms, source) {
                Ok(started) => json!({
                    "ok": started.problems.is_empty(),
                    "session": started.session,
                    "rooms": started.rooms,
                    "problems": started.problems,
                }),
                Err(e) => json!({ "error": e }),
            }
        }

        // Add a room to something already playing. Live streams join in sync; a track four minutes
        // in does not — see `Runtime::media_join`.
        ("POST", "/media/join") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let Some(session) = req.get("session").and_then(Value::as_u64).map(|s| s as u32) else {
                return json!({ "error": "session is required" });
            };
            let mut rt = rt.lock();
            let rooms = match resolve_rooms(&rt, req.get("rooms").or_else(|| req.get("room"))) {
                Ok(rooms) => rooms,
                Err(e) => return json!({ "error": e }),
            };
            let mut problems = Vec::new();
            let mut joined = Vec::new();
            for room in rooms {
                match rt.media_join(session, room) {
                    Ok(started) => {
                        joined.push(room);
                        problems.extend(started.problems);
                    }
                    Err(e) => problems.push(e),
                }
            }
            json!({ "ok": problems.is_empty(), "rooms": joined, "problems": problems })
        }

        // Take a room out of whatever it is playing. The last one out ends the session.
        ("POST", "/media/leave") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let mut rt = rt.lock();
            let rooms = match resolve_rooms(&rt, req.get("rooms").or_else(|| req.get("room"))) {
                Ok(rooms) => rooms,
                Err(e) => return json!({ "error": e }),
            };
            for room in &rooms {
                rt.media_leave(*room);
            }
            json!({ "ok": true, "rooms": rooms })
        }

        // Pause, resume or stop a whole session. Per session because that is what somebody means:
        // pausing for the doorbell should not leave the kitchen playing to nobody.
        ("POST", "/media/transport") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let action = req
                .get("action")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let mut rt = rt.lock();
            // A room is accepted in place of a session id, because whoever is holding a remote in
            // the kitchen knows which room they are standing in and not which session it is part of.
            let session = match req.get("session").and_then(Value::as_u64) {
                Some(s) => s as u32,
                None => {
                    let rooms =
                        match resolve_rooms(&rt, req.get("rooms").or_else(|| req.get("room"))) {
                            Ok(rooms) => rooms,
                            Err(e) => return json!({ "error": e }),
                        };
                    match rooms
                        .first()
                        .and_then(|r| rt.media_session_of(*r))
                        .map(|s| s.id)
                    {
                        Some(s) => s,
                        None => return json!({ "error": "nothing is playing there" }),
                    }
                }
            };
            match rt.media_transport(session, &action) {
                Ok(_) => json!({ "ok": true, "session": session, "action": action }),
                Err(e) => json!({ "error": e }),
            }
        }

        // Where this turn's reply should come out. Asked by the voice switch once per turn,
        // while somebody is still speaking — see `Runtime::voice_output` for why it is asked
        // then rather than pushed when a speaker is adopted.
        //
        // `device` is the name the endpoint gave in its hello, which is what the switch knows it
        // by and what adoption stored as the `Device` property. Not a binding id: the switch has
        // no project and has never seen one.
        ("GET", "/voice/output") => {
            let Some(name) = param("device").filter(|d| !d.trim().is_empty()) else {
                return json!({ "error": "device is required" });
            };
            let rt = rt.lock();
            let Some(binding) = voice_endpoint(&rt, &name) else {
                return json!({ "error": format!("no adopted voice endpoint called `{name}`") });
            };
            let mut answer = serde_json::to_value(rt.voice_output(binding))
                .unwrap_or_else(|_| json!({ "target": "nowhere" }));
            // The room, for the switch to pass to `ai` as context. It already accepts one; until
            // now it could only be told by an environment variable, which works for a bench with
            // one room in it and nowhere else.
            if let Some(room) = rt
                .project
                .room_of(binding)
                .and_then(|r| rt.project.room(r))
                .map(|r| r.title.clone())
                && let Some(obj) = answer.as_object_mut()
            {
                obj.insert("room".into(), json!(room));
            }
            answer
        }

        // How far into a conversation an endpoint is. Reported by whatever is running that
        // conversation, because the device knows only that it was woken — whether a reply is
        // still playing is a fact the switching layer holds and nothing else does.
        //
        // The point of it is the screen in the room: a television showing that the house is
        // listening has to know both edges, and `woke` plus a guess at how long a sentence takes
        // is not a second edge.
        ("POST", "/voice/state") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let name = req
                .get("device")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let state = req.get("state").and_then(Value::as_str).unwrap_or_default();
            let mut rt = rt.lock();
            let Some(binding) = voice_endpoint(&rt, name) else {
                return json!({ "error": format!("no adopted voice endpoint called `{name}`") });
            };
            let mut args = crate::driver::Args::new();
            args.insert("state".into(), json!(state));
            // The same event carries the words a room display needs. Optional so old switches
            // remain valid; empty is meaningful and clears the previous turn when a new wake
            // starts. Bounded at the controller edge so one faulty switch cannot turn every
            // snapshot into an unbounded transcript transport.
            for key in ["transcript", "reply"] {
                if let Some(value) = req.get(key).and_then(Value::as_str) {
                    args.insert(
                        key.into(),
                        json!(value.chars().take(4096).collect::<String>()),
                    );
                }
            }
            // `woke` as well as `activity_changed` on the way in, so a rule written against
            // "somebody spoke to the kitchen speaker" fires from the same report. The contract
            // has always had `woke`; nothing has ever been able to send it.
            // Only the initial listening edge carries a wakeword. Follow-up listening and
            // barge-in are still the same conversation and must not fire a second `woke`.
            if state == "listening"
                && req
                    .get("wakeword")
                    .and_then(Value::as_str)
                    .is_some_and(|word| !word.is_empty())
            {
                let mut woke = crate::driver::Args::new();
                woke.insert(
                    "model".into(),
                    json!(req.get("wakeword").and_then(Value::as_str).unwrap_or("")),
                );
                let _ = rt.report_from_device(binding, "woke", &woke);
            }
            match rt.report_from_device(binding, "activity_changed", &args) {
                Ok(_) => json!({ "ok": true, "binding": binding }),
                Err(e) => json!({ "error": e.to_string() }),
            }
        }

        // Compatibility write for older configurators. Voice is now a room-level selection; when
        // this ticks one binding it clears the others in the same room under the same runtime lock.
        // Null still unticks only the named binding.
        ("POST", "/binding/voice") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let Some(id) = req.get("binding").and_then(Value::as_u64).map(|b| b as u32) else {
                return json!({ "error": "binding is required" });
            };
            let over_media = match req.get("over_media") {
                None | Some(Value::Null) => None,
                Some(v) => match serde_json::from_value::<OverMedia>(v.clone()) {
                    Ok(m) => Some(m),
                    Err(_) => return json!({ "error": "over_media must be `duck` or `pause`" }),
                },
            };
            let mut rt = rt.lock();
            // Refused rather than stored on anything else, because a tick on a light is not a
            // harmless no-op: it would show in the room's list of places to answer from and
            // resolve to an output that can never play a sound.
            if over_media.is_some()
                && !rt
                    .contract_of(id)
                    .is_some_and(|c| c.cap("has_voice").as_bool() == Some(true))
            {
                return json!({
                    "error": "that binding is not an output that can play voice",
                });
            }
            if over_media.is_some()
                && let Some(room_bindings) = rt
                    .project
                    .room_of(id)
                    .and_then(|room| rt.project.room(room))
                    .map(|room| room.bindings.clone())
            {
                for binding in &mut rt.project.bindings {
                    if room_bindings.contains(&binding.id) {
                        binding.voice_out = None;
                    }
                }
            }
            let Some(binding) = rt.project.bindings.iter_mut().find(|b| b.id == id) else {
                return json!({ "error": format!("no binding {id}") });
            };
            binding.voice_out = over_media;
            json!({ "ok": true, "over_media": over_media })
        }

        // Which voice endpoint this room uses, what it does to media, and whether a reply is worth
        // waking the room for. One room-level write so changing the dropdown cannot briefly leave
        // two outputs selected between separate requests. `wake` remains independently optional
        // for compatibility with the original room switch.
        ("POST", "/room/voice") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let Some(id) = req.get("room").and_then(Value::as_u64).map(|r| r as u32) else {
                return json!({ "error": "room is required" });
            };
            let wake = match req.get("wake") {
                None => None,
                Some(value) => match value.as_bool() {
                    Some(wake) => Some(wake),
                    None => return json!({ "error": "wake must be true or false" }),
                },
            };
            let output = match req.get("output") {
                None => None,
                Some(Value::Null) => Some(None),
                Some(value) => match value.as_u64() {
                    Some(binding) => Some(Some(binding as u32)),
                    None => return json!({ "error": "output must be a binding id or null" }),
                },
            };
            let over_media = match req.get("over_media") {
                None | Some(Value::Null) => None,
                Some(value) => match serde_json::from_value::<OverMedia>(value.clone()) {
                    Ok(mode) => Some(mode),
                    Err(_) => {
                        return json!({ "error": "over_media must be `duck` or `pause`" });
                    }
                },
            };
            if wake.is_none() && output.is_none() {
                return json!({ "error": "wake or output is required" });
            };
            let mut rt = rt.lock();
            let Some(bindings) = rt.project.room(id).map(|room| room.bindings.clone()) else {
                return json!({ "error": format!("no room {id}") });
            };
            if let Some(Some(binding)) = output {
                if !bindings.contains(&binding) {
                    return json!({ "error": "that voice output is not in this room" });
                }
                if !rt
                    .contract_of(binding)
                    .is_some_and(|contract| contract.cap("has_voice").as_bool() == Some(true))
                {
                    return json!({ "error": "that binding cannot play voice" });
                }
            }
            if let Some(wake) = wake
                && let Some(room) = rt.project.rooms.iter_mut().find(|room| room.id == id)
            {
                room.voice_wake = wake;
            }
            if let Some(selected) = output {
                for binding in &mut rt.project.bindings {
                    if bindings.contains(&binding.id) {
                        binding.voice_out = None;
                    }
                }
                if let Some(selected) = selected {
                    let can_mix = rt
                        .contract_of(selected)
                        .is_some_and(|contract| contract.cap("has_mixing").as_bool() == Some(true));
                    let mode = over_media.unwrap_or(if can_mix {
                        OverMedia::Duck
                    } else {
                        OverMedia::Pause
                    });
                    if let Some(binding) = rt
                        .project
                        .bindings
                        .iter_mut()
                        .find(|binding| binding.id == selected)
                    {
                        binding.voice_out = Some(mode);
                    }
                }
            }
            let room = rt.project.room(id).expect("the room was checked above");
            let selected = bindings.iter().find_map(|binding| {
                rt.project
                    .binding(*binding)
                    .and_then(|binding| binding.voice_out.map(|mode| (binding.id, mode)))
            });
            json!({
                "ok": true,
                "wake": room.voice_wake,
                "output": selected.map(|(binding, _)| binding),
                "over_media": selected.map(|(_, mode)| mode),
            })
        }

        ("POST", "/room/remove") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let Some(id) = req.get("room").and_then(Value::as_u64) else {
                return json!({ "error": "room is required" });
            };
            let mut rt = rt.lock();
            let id = id as u32;
            // Devices outlive the room; they just stop being anywhere.
            rt.project.rooms.retain(|r| r.id != id);
            // So does the drawing. The shape that was this room stays on the plan and goes back
            // to being an unlinked one — deleting walls because a room record was deleted would
            // be a strange thing for a floorplan to do.
            rt.project.floorplan.forget_room(id);
            // The picture does not, because nothing else refers to it: a blob keyed on a room id
            // that no longer exists is four megabytes in every export from here on, and the next
            // room to be given that id would inherit somebody else's kitchen.
            if let Some(store) = store {
                let _ = store.lock().clear_room_background(id);
            }
            json!({ "ok": true })
        }

        ("POST", "/device/rename") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let (Some(device), Some(name)) = (
                req.get("device").and_then(Value::as_u64),
                req.get("name").and_then(Value::as_str),
            ) else {
                return json!({ "error": "device and name are both required" });
            };
            let mut rt = rt.lock();
            let device = device as u32;
            let old = rt.project.device(device).map(|d| d.name.clone());
            if let Some(d) = rt.project.devices.iter_mut().find(|d| d.id == device) {
                d.name = name.to_string();
            }
            // Bindings named after the device follow it, so a rename does not leave
            // "Old Name Occupancy" behind.
            if let Some(old) = old {
                for b in rt
                    .project
                    .bindings
                    .iter_mut()
                    .filter(|b| b.device == device)
                {
                    if b.name == old {
                        b.name = name.to_string();
                    } else if let Some(rest) = b.name.strip_prefix(&old) {
                        b.name = format!("{name}{rest}");
                    }
                }
            }
            json!({ "ok": true })
        }

        ("POST", "/device/dummy-copy") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let Some(device) = req.get("device").and_then(Value::as_u64) else {
                return json!({ "error": "device is required" });
            };
            let mut rt = rt.lock();
            match rt.clone_as_dummy(device as u32) {
                Ok(copy) => json!({ "ok": true, "device": copy }),
                Err(error) => json!({ "error": error }),
            }
        }

        // Simulation is a mode on an installed real driver, not a separate driver. This creates
        // its declared bindings with resolved contracts, but deliberately never binds or polls
        // the real implementation.
        ("POST", "/device/simulated") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let Some(driver_id) = req.get("driver_id").and_then(Value::as_str) else {
                return json!({ "error": "driver_id is required" });
            };
            let room = req
                .get("room")
                .and_then(Value::as_u64)
                .map(|room| room as u32);
            let mut rt = rt.lock();
            match rt.add_simulated_device(driver_id, room) {
                Ok(device) => json!({ "ok": true, "device": device }),
                Err(error) => json!({ "error": error }),
            }
        }

        ("POST", "/device/remove") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let Some(device) = req.get("device").and_then(Value::as_u64) else {
                return json!({ "error": "device is required" });
            };
            // Take everything behind it as well. Not the default: removing a hub is usually a
            // mistake somebody is one click from making, and the devices behind it are the ones
            // they would miss. Asked for explicitly, it is the only sane answer — the caller has
            // been shown what goes.
            let cascade = req.get("cascade").and_then(Value::as_bool).unwrap_or(false);
            let mut rt = rt.lock();
            let device = device as u32;
            // Removing a bridge would strand everything behind it.
            let children = rt.project.children_of(device).count();
            if children > 0 && !cascade {
                return json!({
                    "error": format!("{children} device(s) live behind this one — remove them first"),
                    // Named so a caller can offer to take them rather than parse the sentence.
                    "children": children,
                });
            }
            if cascade {
                rt.forget_subtree(device);
            } else {
                rt.forget_device(device);
            }
            json!({ "ok": true })
        }

        // The order rooms and devices are drawn in, which is the installer's own order and not
        // one this can derive. A house is walked in a sequence — front door, hall, living room —
        // and a tree sorted by the order things happened to be adopted in is a tree nobody can
        // find anything in.
        //
        // A partial list is a reorder of that subset in place: the positions those ids occupy
        // stay theirs, and only their contents are shuffled. That is what lets the tree reorder
        // one room's devices by sending that room's devices, without claiming anything about
        // where every other device in the house sits.
        ("POST", "/project/order") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let ids = |key: &str| -> Option<Vec<u32>> {
                Some(
                    req.get(key)?
                        .as_array()?
                        .iter()
                        .filter_map(|v| v.as_u64().map(|n| n as u32))
                        .collect(),
                )
            };
            let (rooms, devices) = (ids("rooms"), ids("devices"));
            if rooms.is_none() && devices.is_none() {
                return json!({ "error": "rooms and/or devices is required, as a list of ids" });
            }
            let mut rt = rt.lock();
            if let Some(rooms) = rooms {
                rt.project.reorder_rooms(&rooms);
            }
            if let Some(devices) = devices {
                rt.project.reorder_devices(&devices);
            }
            json!({ "ok": true })
        }

        // Write a scene out, rather than keep the one a room is already in.
        //
        // `/scene/capture` below is still how anybody arrives at a scene by feel: get the room
        // right, then keep it. This is the other way round — somebody at a drawing board saying
        // what the room *should* be, one fixture at a time, with nothing switched on. Same
        // `put_scene`, so the same name over rooms that overlap replaces rather than doubles,
        // and the two ways of making a scene cannot produce two scenes. Overlap rather than the
        // same list, because neither caller types that list: a capture derives it from the open
        // space and the drawing board from which fixtures were touched, so the same name saved
        // twice with a bulb added in between would otherwise be two.
        //
        // Note what is missing: there is no way to name a room in a step. `SceneStep` carries a
        // binding and nothing else, so a scene that activates a scene — the stack overflow in
        // the middle of somebody's evening — is unrepresentable on this route rather than
        // refused by a check here that could be forgotten. See `house::scene`'s module docs.
        ("POST", "/scene") => {
            // Typed rather than picked out of a `Value`, so a step missing its command is
            // refused by the parser instead of arriving as a `null` for a check further down to
            // remember. Parsed with the lock not held: a malformed body is the common case at an
            // unauthenticated boundary, and nothing about it needs the house stopped.
            let Ok(req) = serde_json::from_slice::<WrittenScene>(body) else {
                return json!({ "error":
                    "body is {id?: scene id, title, rooms: [room id], steps: [{binding, command, args}]}" });
            };
            let mut rt = rt.lock();
            if let Err(error) = validate_written_scene(&rt, &req) {
                return json!({ "error": error });
            }
            let animation = req.animation.clone();
            let id = match req.id {
                Some(id) => match rt.project.update_scene(
                    id,
                    &req.title,
                    req.rooms.clone(),
                    req.steps.clone(),
                ) {
                    Ok(id) => id,
                    Err(error) => return json!({ "error": error }),
                },
                None => rt
                    .project
                    .put_scene(&req.title, req.rooms.clone(), req.steps.clone()),
            };
            if let Some(scene) = rt.project.scenes.iter_mut().find(|scene| scene.id == id) {
                scene.animation = animation;
            }
            let scene = rt.project.scene(id).expect("a scene just saved").clone();
            let deployment = rt.project.scene_deployment(&scene);
            json!({ "ok": true, "scene": id, "document": scene, "deployment": deployment })
        }

        // Merely reading never writes a bridge. Each document says whether Core owns it or it is
        // a read-only borrowed provider resource; only an explicit `/scene/native` synchronize
        // may publish a Juno-owned one.
        ("GET", "/scenes") => {
            let rt = rt.lock();
            let scenes: Vec<Value> = rt
                .project
                .scenes
                .iter()
                .map(|scene| {
                    json!({
                        "scene": scene,
                        "deployment": rt.project.scene_deployment(scene),
                    })
                })
                .collect();
            json!({
                "scenes": scenes,
                "storage": "mixed",
                "bridge_writes": "explicit_juno_owned_only",
            })
        }

        // Simulate a saved scene or an unsaved editor draft against the world model. This uses
        // the same deterministic action trace as automation preview and never dispatches a
        // command, so dragging a level slider is safe against a real house.
        ("POST", "/scene/preview") | ("POST", "/scene/plan") => {
            let Ok(value) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let rt = rt.lock();
            let scene = if let Some(id) = value.get("scene").and_then(Value::as_u64) {
                let Some(scene) = rt.project.scene(id as u32) else {
                    return json!({ "error": format!("no scene {id}") });
                };
                scene.clone()
            } else {
                let Ok(req) = serde_json::from_value::<WrittenScene>(value) else {
                    return json!({ "error":
                        "body is {scene: id} or {title, rooms, steps}" });
                };
                if let Err(error) = validate_written_scene(&rt, &req) {
                    return json!({ "error": error });
                }
                crate::house::scene::Scene {
                    id: req.id.unwrap_or(0),
                    key: req.title.trim().to_lowercase().replace(' ', "_"),
                    title: req.title.trim().to_string(),
                    rooms: req.rooms,
                    steps: req.steps,
                    authority: crate::house::scene::SceneAuthority::Juno,
                    borrowed: None,
                    animation: req.animation,
                }
            };
            let deployment = rt.project.scene_deployment(&scene);
            let preview = (path == "/scene/preview").then(|| scene_preview(&rt, &scene));
            json!({ "ok": true, "scene": scene, "preview": preview,
                "deployment": deployment, "bridge_writes": false })
        }

        // Save what a room is doing now, under a name.
        //
        // Capture rather than a form, because the way anybody arrives at a scene is by getting
        // the room right and then wanting to keep it. Describing the same arrangement in a
        // dialogue — five lights, a level and a color each — is a thing nobody would finish.
        ("POST", "/scene/capture") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let Some(title) = req.get("title").and_then(Value::as_str) else {
                return json!({ "error": "title is required" });
            };
            let mut rt = rt.lock();
            // `rooms` for a space that is several of them — an open plan, or any grouping the
            // walls do not agree with. `room` for the ordinary one. Neither is a scene of the
            // whole house, which is a different and real thing: "bedtime" is not a room's
            // business.
            let named: Vec<&str> = match req.get("rooms").and_then(Value::as_array) {
                Some(list) => list.iter().filter_map(Value::as_str).collect(),
                None => req
                    .get("room")
                    .and_then(Value::as_str)
                    .into_iter()
                    .filter(|q| !q.trim().is_empty())
                    .collect(),
            };
            let mut rooms = Vec::new();
            for q in named {
                match ai::resolve_room(&rt.project, q) {
                    Ok(r) => rooms.push(r),
                    Err(_) => return json!({ "error": format!("no room matching `{q}`") }),
                }
            }
            match rt.capture_scene(&rooms, title) {
                Ok(id) => json!({ "ok": true, "scene": id }),
                Err(e) => json!({ "error": e }),
            }
        }

        ("POST", "/scene/activate") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let Some(id) = req.get("scene").and_then(Value::as_u64) else {
                return json!({ "error": "scene is required" });
            };
            let mut rt = rt.lock();
            let mode = match req.get("mode").and_then(Value::as_str) {
                Some("dynamic") => crate::driver::SceneRecall::Dynamic,
                _ => crate::driver::SceneRecall::Static,
            };
            let outcome = rt.activate_scene_with_mode(id as u32, mode);
            json!({ "ok": outcome.problems.is_empty(),
                    "did": outcome.steps, "problems": outcome.problems })
        }

        ("POST", "/scene/native") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let Some(id) = req.get("scene").and_then(Value::as_u64) else {
                return json!({ "error": "scene is required" });
            };
            let operation = match req.get("operation").and_then(Value::as_str) {
                Some("synchronize") => crate::driver::SceneOperation::Synchronize,
                Some("detach") => crate::driver::SceneOperation::Detach,
                Some("status") | None => crate::driver::SceneOperation::Status,
                Some(other) => return json!({ "error": format!("unknown operation `{other}`") }),
            };
            let mut rt = rt.lock();
            match rt.scene_native(id as u32, operation) {
                Ok((response, events)) => json!({
                    "ok": matches!(response.disposition,
                        crate::driver::GroupDisposition::Handled
                            | crate::driver::GroupDisposition::Queued),
                    "response": response,
                    "events": events,
                }),
                Err(error) => json!({ "error": error }),
            }
        }

        ("POST", "/scene/remove") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let Some(id) = req.get("scene").and_then(Value::as_u64) else {
                return json!({ "error": "scene is required" });
            };
            let mut rt = rt.lock();
            match rt.project.remove_scene(id as u32) {
                Ok(true) => json!({ "ok": true }),
                Ok(false) => json!({ "error": format!("no scene {id}") }),
                Err(error) => json!({ "error": error }),
            }
        }

        ("POST", "/room") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let Some(title) = req.get("title").and_then(Value::as_str) else {
                return json!({ "error": "title is required" });
            };
            let key = req
                .get("key")
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| title.to_lowercase().replace(' ', "_"));
            let mut rt = rt.lock();
            let id = rt.project.add_room(&key, title);
            // Only when one was chosen. Left out, the tree reads the name — see `Room::icon`.
            if let Some(icon) = req.get("icon").and_then(Value::as_str)
                && let Some(room) = rt.project.rooms.iter_mut().find(|r| r.id == id)
            {
                room.icon = icon.to_string();
            }
            json!({ "ok": true, "room": id })
        }

        // Setup is a conversation with a driver: core renders whatever it returns and
        // performs the I/O, without knowing anything about the vendor.
        ("POST", "/setup/start") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            // Browsing an existing bridge rather than pairing a new one: a second bulb should
            // not mean pressing the link button again.
            let (driver_id, seed) = if let Some(bridge) = req.get("device").and_then(Value::as_u64)
            {
                match crate::discovery::browse_seed(&rt.lock(), bridge as u32) {
                    Ok(pair) => pair,
                    Err(e) => return json!({ "error": e }),
                }
            } else {
                let Some(driver) = req.get("driver_id").and_then(Value::as_str) else {
                    return json!({ "error": "driver_id or device is required" });
                };
                // Started from a row in Discovery, which means the search this flow opens with
                // has already happened and its answer is the row that was pressed.
                let found = req
                    .get("address")
                    .and_then(Value::as_str)
                    .and_then(|address| survey.lock().seed_for(address))
                    .unwrap_or(Value::Null);
                (driver.to_string(), found)
            };

            // Which way in was chosen, for a driver that offers more than one. It reaches the
            // flow rather than only the device, because for some drivers it *is* the flow: a
            // Qolsys panel over the security protocol wants a token off a settings page, and
            // the same panel over the automation protocol wants a certificate exchange. A
            // driver that offers one connection never sees this and never asks.
            let chose = req.get("connection").and_then(Value::as_u64);

            // A pairing is a conversation with hardware — "press the link button", then poll
            // until it has been. Answering when it is *ready for a person* rather than when
            // it is finished is the whole design; see `api::job`.
            let wanted = driver_id.clone();
            setup_job(rt, survey, jobs, &driver_id, None, move |rt, say, stop| {
                let mut seeded = crate::discovery::start_seed_with(&rt.lock(), &wanted, seed);
                if let Some(c) = chose {
                    // An opening scan that found nothing seeds `Null`, and the answer has to
                    // survive that. It is the pairing case exactly: a Qolsys panel announces
                    // nothing over SDDP when it is being added as an IQ Remote, because there
                    // the panel is the one about to dial us. Dropping the answer into a `Null`
                    // sent the flow down the other connection's branch, which then said no
                    // panel was advertising — for a setup that never wanted one to be.
                    if !seeded.is_object() {
                        seeded = json!({});
                    }
                    seeded["connection"] = json!(c);
                }
                crate::discovery::begin(rt, &wanted, seeded, say, stop)
            })
        }

        ("POST", "/setup/advance") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let Ok(session) =
                serde_json::from_value(req.get("session").cloned().unwrap_or(Value::Null))
            else {
                return json!({ "error": "session is required" });
            };
            let input: crate::driver::Args = req
                .get("input")
                .and_then(Value::as_object)
                .map(|m| m.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
                .unwrap_or_default();

            // Resumed rather than restarted: the session carries where the conversation had
            // got to, so this is the next turn of it, run the same way.
            let session: crate::discovery::Session = session;
            let about = session.driver_id.clone();
            setup_job(
                rt,
                survey,
                jobs,
                &about,
                Some(session.id),
                move |rt, say, stop| crate::discovery::resume(rt, session, &input, say, stop),
            )
        }

        // Adopt what a finished flow confirmed.
        ("POST", "/setup/adopt") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            // No room is a legitimate answer: a bridge paired in a cupboard has no room, and
            // its lights are filed later by whoever knows which one is the landing. A room
            // that was *named* and does not exist is still an error — that is a typo, not a
            // decision to leave them unplaced.
            let room_q = req
                .get("room")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let driver = req.get("driver_id").and_then(Value::as_str).unwrap_or("");
            let devices: Vec<crate::driver::host::Candidate> = req
                .get("devices")
                .and_then(|d| serde_json::from_value(d.clone()).ok())
                .unwrap_or_default();

            // Upstream's lock, and an optional room: no room is a legitimate answer for a
            // bridge paired in a cupboard, but a room that was *named* and does not exist is
            // still a typo rather than a decision.
            let mut rt = rt.lock();
            let room = match room_q {
                Some(q) => match ai::resolve_room(&rt.project, q) {
                    Ok(r) => Some(r),
                    Err(_) => return json!({ "error": format!("no room matching `{q}`") }),
                },
                None => None,
            };

            // Which bridge these go behind. The flow says so when it just paired one; the
            // configurator says so when adding to an existing one.
            let parent = req.get("parent").and_then(Value::as_u64).map(|p| p as u32);

            // Which of the driver's connections these were set up on, when it offers more than
            // one. Asked before the flow opens rather than during it, because the answer is
            // what decides which flow runs — see the configurator's `addTo`.
            let connection = req
                .get("connection")
                .and_then(Value::as_u64)
                .map(|c| c as crate::driver::manifest::LocalId);

            let rules: Vec<crate::driver::host::ImportedRule> = req
                .get("rules")
                .and_then(|r| serde_json::from_value(r.clone()).ok())
                .unwrap_or_default();

            let mut added = Vec::new();
            let mut problems = Vec::new();
            let mut fresh_bridge: Option<u32> = None;
            // What each offered device became, by position — the handle an imported rule needs.
            // Kept separately from `added` because that skips failures, so its indices stop
            // lining up with the list the driver was pointing into the moment anything goes wrong.
            let mut became: Vec<Option<u32>> = Vec::with_capacity(devices.len());

            for candidate in &devices {
                // A bridge in the same batch is the parent of everything after it.
                let under = parent.or(fresh_bridge);
                match rt.adopt_under(candidate, driver, room, None, under) {
                    Ok(a) => {
                        // Said out loud rather than swallowed: a device recorded against the
                        // wrong connection dials the wrong port for ever, and silence here
                        // would leave it looking like hardware that stopped answering.
                        if let Some(c) = connection
                            && let Err(e) = rt.set_connection(a.device, c)
                        {
                            problems.push(format!("{}: {e}", a.name));
                        }
                        if rt
                            .manifest_of(a.device)
                            .is_some_and(|m| m.needs_parent().is_none())
                            && rt
                                .project
                                .bindings_of(a.device)
                                .any(|b| b.proxy_type == "bridge")
                        {
                            fresh_bridge = Some(a.device);
                        }
                        added.push(json!({
                            "name": a.name, "verified": a.verified, "device": a.device,
                            // Where it actually went, which is not always where the batch said:
                            // a candidate that named its own room went there instead.
                            "room": a.room,
                        }));
                        became.push(Some(a.device));
                    }
                    Err(e) => {
                        problems.push(format!("{}: {e}", candidate.label));
                        became.push(None);
                    }
                }
            }

            // Only now, with every device in the project and filed into its room, can a rule that
            // names them be resolved. They arrive disabled, tagged with the driver that read them.
            let (imported, refused) = rt.import_rules(&rules, &became, driver);
            problems.extend(refused);

            let scenes: Vec<crate::driver::host::ImportedScene> = req
                .get("scenes")
                .and_then(|s| serde_json::from_value(s.clone()).ok())
                .unwrap_or_default();
            let (kept, unkept) = rt.import_scenes(&scenes, &became);
            problems.extend(unkept);

            let browse = fresh_bridge.filter(|device| {
                rt.manifest_of(*device)
                    .is_some_and(|manifest| manifest.discovery.adopt_as.is_some())
            });

            // `browse` is added below rather than here, and only when there is one. An
            // `Option<DeviceId>` serialises to `null`, the client's own type says
            // `browse?: number`, and the wizard tests `browse !== undefined` — which is the
            // right thing to write against that type and read `null` as a device to go and
            // browse. So every ordinary device adopted through the wizard finished by asking
            // the controller to set up device `null`, and got "driver_id or device is
            // required" over the top of the thing it had just added. Absent is the shape the
            // client was promised.
            let mut answer = json!({
                "ok": problems.is_empty(),
                "added": added,
                // Rules brought over from the far side, all of them switched off. Named back so
                // the wizard can say how many are waiting rather than leaving somebody to find
                // them on the automations page by accident.
                "imported": imported,
                // Named arrangements brought over. Live, unlike the rules — a scene does nothing
                // until somebody asks for it.
                "scenes": kept,
                "problems": problems,
                // What this driver declared that looks wrong for the kind of thing it is. Shown
                // here because this is the one moment the person who can fix it is looking at the
                // device — later it surfaces as a missing slider, or a rule that cannot be
                // written, with nothing pointing back at the cause.
                //
                // Advisory: a device really might be a light that does not dim.
                "check": rt.driver_findings(driver),
            });
            if let Some(device) = browse
                && let Some(object) = answer.as_object_mut()
            {
                object.insert("browse".into(), json!(device));
            }
            answer
        }

        // Every adapter this controller has installed, and how it is getting on.
        //
        // An adapter is a whole foreign system — a Zigbee mesh, a Control4 project — behind a
        // child process, and until this existed none of that was visible: the configurator
        // could see the driver in the list and nothing about whether it was running, what it
        // was offering, or why it kept restarting. `restarts` is the useful number. An adapter
        // that starts, dies, and starts again looks identical to a healthy one in a snapshot,
        // and only the count gives it away.
        ("GET", "/adapters") => {
            let rt = rt.lock();
            let health: std::collections::BTreeMap<String, (bool, u64, u32)> = rt
                .adapters
                .health()
                .into_iter()
                .map(|(id, running, dropped, restarts)| (id, (running, dropped, restarts)))
                .collect();
            let pending = rt.pending_nodes();
            // Why an adapter is not running, when the reason is not the adapter. A driver whose
            // manifest names a container, on a controller with no Docker, is installed and
            // correct and will never start — and "not running" on its own reads as a crash.
            let blocked: std::collections::BTreeMap<String, String> =
                rt.adapters.blocked().into_iter().collect();

            let out: Vec<Value> = rt
                .available_drivers()
                .into_iter()
                .filter(|d| d.runtime == "adapter")
                .map(|d| {
                    let (running, dropped, restarts) =
                        health.get(&d.driver_id).copied().unwrap_or((false, 0, 0));
                    // The devices that *are* the far side — a coordinator each. Everything
                    // else with this driver_id is a node behind one of them.
                    let coordinators: Vec<Value> = rt
                        .project
                        .devices
                        .iter()
                        // Under the adapter, not at the top of the tree — the adapter itself is
                        // the parentless one now. See `Runtime::adapter_device`.
                        .filter(|x| {
                            x.driver_id == d.driver_id
                                && x.parent.is_some()
                                && x.parent == rt.adapter_device(&d.driver_id)
                        })
                        .map(|x| {
                            let status = rt.adapters.coordinator_status(&d.driver_id, x.id);
                            json!({
                                "id": x.id,
                                "name": x.name,
                                "online": status.as_ref().map(|(online, _)| *online),
                                "detail": status.as_ref().map(|(_, detail)| detail),
                                "children": rt
                                    .project
                                    .devices
                                    .iter()
                                    .filter(|c| c.parent == Some(x.id))
                                    .count(),
                                "offering": pending
                                    .get(&d.driver_id)
                                    .map(|ns| ns.iter().filter(|(c, _)| *c == x.id).count())
                                    .unwrap_or(0),
                            })
                        })
                        .collect();
                    json!({
                        "driver_id": d.driver_id,
                        "name": d.name,
                        "manufacturer": d.manufacturer,
                        "version": d.version,
                        "devices": d.devices,
                        "coordinators": coordinators,
                        // Nothing spawns until a coordinator exists — so "not running" with no
                        // coordinator is the normal resting state, not a fault. The
                        // configurator needs both numbers to tell those apart.
                        "running": running,
                        "restarts": restarts,
                        "dropped": dropped,
                        "offering": pending.get(&d.driver_id).map_or(0, Vec::len),
                        // Whether there is a screen of its own to show. The page itself is a
                        // second request, because it is large and most renders do not need it.
                        "has_ui": rt.driver_ui(&d.driver_id).is_some(),
                        // A sentence, or absent. Present means nothing will happen until
                        // somebody acts on it.
                        "blocked": blocked.get(&d.driver_id),
                    })
                })
                .collect();
            json!({ "adapters": out })
        }

        // The settings page a driver ships with, as text for the configurator to render.
        //
        // Returned as a string in JSON rather than served as a page on purpose: the controller
        // serves no HTML, and a driver's screen belongs to the process that already draws
        // screens. See `Runtime::driver_ui`.
        ("GET", "/adapter/ui") => {
            let Some(driver_id) = param("driver_id") else {
                return json!({ "error": "driver_id is required" });
            };
            match rt.lock().driver_ui(&driver_id) {
                Some(html) => json!({ "driver_id": driver_id, "html": html }),
                None => json!({ "error": format!("`{driver_id}` ships no UI") }),
            }
        }

        // Put an adapter's own device in the project.
        //
        // An adapter has no setup conversation to run — there is no module in this process to
        // hold one, only a child process that is not started until something needs it — so the
        // ordinary Add opened a flow that finished having offered nothing, and said so: "the
        // driver finished without offering anything to add". There was nothing wrong except that
        // it had been asked the wrong question. The answer for a protocol stack is not a
        // conversation, it is a device: the place its address and its process health live, with
        // its radios underneath.
        //
        // Installing one already makes this device — see `ensure_adapter_device` — so this is
        // for the case where it is missing: a controller whose house was saved before the driver
        // arrived, or before it shipped inside the controller at all. Idempotent, because the
        // honest answer to "add it" when it is already there is to say which one it is.
        ("POST", "/adapter/add") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let Some(driver_id) = req.get("driver_id").and_then(Value::as_str) else {
                return json!({ "error": "driver_id is required" });
            };
            let mut rt = rt.lock();
            let adapter = rt
                .manifest_of_driver(driver_id)
                .is_some_and(|m| m.driver.runtime == crate::driver::manifest::Runtime::Adapter);
            if !adapter {
                return json!({ "error": format!("`{driver_id}` is not an adapter") });
            }
            match rt.ensure_adapter_device(driver_id) {
                Ok(device) => json!({ "device": device }),
                Err(e) => json!({ "error": e }),
            }
        }

        // What an adapter's container has been saying, as text.
        //
        // The driver's own screen draws it. Whoever is looking at that screen is the person who
        // needs the log, and they are not necessarily anywhere near a shell on this controller.
        ("GET", "/adapter/container/log") => {
            let Some(device) = param("device").and_then(|d| d.parse::<u32>().ok()) else {
                return json!({ "error": "device is required" });
            };
            let lines = param("lines")
                .and_then(|n| n.parse::<u32>().ok())
                .unwrap_or(300);
            match rt.lock().adapter_container_log(device, lines) {
                Ok(text) => json!({ "device": device, "log": text }),
                Err(e) => json!({ "error": e }),
            }
        }

        // Clear the accounts a service is holding, keeping the rest of what it knows.
        //
        // The one to reach for before the reset below. A service that has locked the controller
        // out is holding an account in a file; its library is in the same volume and has nothing
        // to do with it.
        ("POST", "/adapter/container/forget-signin") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let Some(device) = req.get("device").and_then(Value::as_u64) else {
                return json!({ "error": "device is required" });
            };
            match rt.lock().forget_adapter_credentials(device as u32) {
                Ok(driver_id) => json!({ "ok": true, "driver_id": driver_id }),
                Err(e) => json!({ "error": e }),
            }
        }

        // Throw away the container behind an adapter, and everything it had learned.
        //
        // A button rather than a paragraph telling somebody to run `docker volume rm`. It is the
        // way out of one dead end — a service holding an account the house has lost — and it is
        // destructive, so the screen that offers it asks first.
        ("POST", "/adapter/container/reset") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let Some(device) = req.get("device").and_then(Value::as_u64) else {
                return json!({ "error": "device is required" });
            };
            match rt.lock().reset_adapter_container(device as u32) {
                Ok(driver_id) => json!({ "ok": true, "driver_id": driver_id }),
                Err(e) => json!({ "error": e }),
            }
        }

        // What the driver's own screen draws, as its adapter last published it.
        //
        // Per coordinator rather than per driver: one adapter process holds every Zigbee network
        // in the house, and a page showing the garage mesh's neighbour table on the ground floor
        // radio would be worse than showing nothing. Served rather than folded into `/adapters`
        // because it is large, it changes whenever anything on the radio moves, and only the
        // driver's own page has any use for it.
        ("GET", "/adapter/detail") => {
            let Some(device) = param("device").and_then(|d| d.parse::<u32>().ok()) else {
                return json!({ "error": "device is required" });
            };
            match rt.lock().adapter_detail(device) {
                Some(data) => json!({ "device": device, "data": data }),
                // Not an error. An adapter that has not published yet and one that never will
                // look the same from here, and both mean "nothing to draw".
                None => json!({ "device": device, "data": Value::Null }),
            }
        }

        // Nodes an adapter has reported that nothing in the project claims.
        //
        // The mesh equivalent of the discovery list, and offered for the same reason: a
        // coordinator listing a device is not consent to put it in somebody's house.
        ("GET", "/adapter/nodes") => {
            let rt = rt.lock();
            let offers: Vec<Value> = rt
                .pending_nodes()
                .iter()
                .flat_map(|(driver, nodes)| {
                    nodes.iter().map(move |(coord, n)| {
                        json!({
                            "driver": driver,
                            "coordinator": coord,
                            "node": n.node,
                            "name": n.name,
                            "kind": n.kind,
                            "manufacturer": n.manufacturer,
                            "model": n.model,
                            "online": n.online,
                            // Where the far side says it lives. A suggestion — see
                            // `adapter::Node::room`.
                            "room": n.room,
                        })
                    })
                })
                .collect();
            json!({ "nodes": offers })
        }

        // Adopt offered nodes. `nodes` is a list of node ids for one coordinator; omitting it
        // takes everything that coordinator is offering, which is what importing a system
        // somebody already commissioned actually means.
        ("POST", "/adapter/adopt") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let Some(coord) = req
                .get("coordinator")
                .and_then(Value::as_u64)
                .map(|c| c as u32)
            else {
                return json!({ "error": "coordinator is required" });
            };
            let mut rt = rt.lock();
            let Some(driver) = rt.project.device(coord).map(|d| d.driver_id.clone()) else {
                return json!({ "error": format!("no device {coord}") });
            };

            // The room a node names wins; this is where the rest go. Falling back to the
            // coordinator's own room would put a mesh in a cupboard, so it is asked for.
            let fallback = match req.get("room").and_then(Value::as_str) {
                Some(q) => match ai::resolve_room(&rt.project, q) {
                    Ok(r) => r,
                    Err(_) => return json!({ "error": format!("no room matching `{q}`") }),
                },
                None => match rt.project.rooms.first().map(|r| r.id) {
                    Some(r) => r,
                    None => return json!({ "error": "this project has no rooms yet" }),
                },
            };

            let wanted: Option<Vec<String>> = req.get("nodes").and_then(|n| {
                n.as_array().map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
            });
            let offers: Vec<crate::driver::Node> = rt
                .pending_nodes()
                .get(&driver)
                .map(|list| {
                    list.iter()
                        .filter(|(c, _)| *c == coord)
                        .map(|(_, n)| n.clone())
                        .filter(|n| wanted.as_ref().is_none_or(|w| w.contains(&n.node)))
                        .collect()
                })
                .unwrap_or_default();

            let (mut added, mut problems) = (Vec::new(), Vec::new());
            for node in &offers {
                match rt.adopt_node(&driver, coord, node, Some(fallback)) {
                    Ok(device) => added.push(json!({ "device": device, "name": node.name })),
                    Err(e) => problems.push(format!("{}: {e}", node.name)),
                }
            }
            json!({ "ok": problems.is_empty(), "added": added, "problems": problems })
        }

        // What every installed driver declared, and what looks off about it.
        ("GET", "/drivers/check") => {
            let rt = rt.lock();
            let checks: Vec<Value> = rt
                .available_drivers()
                .into_iter()
                .filter_map(|d| {
                    let findings = rt.driver_findings(&d.driver_id);
                    if findings.is_empty() {
                        return None;
                    }
                    Some(json!({
                        "driver_id": d.driver_id,
                        "name": d.name,
                        "devices": d.devices,
                        "likely": crate::driver::lint::has_likely_problem(&findings),
                        "findings": findings,
                    }))
                })
                .collect();
            json!({ "drivers": checks })
        }

        _ => json!({ "error": format!("no route for {method} {path}") }),
    }
}

/// Take the builds a controller is allowed to take, and say so about the ones it is not.
///
/// Run once at start, because a controller that has been up for a month is a controller whose
/// drivers were current a month ago, and nothing else asks: the Drivers page answers it, but
/// only for somebody who happens to open the Drivers page.
///
/// What "allowed" means is [`catalog::Update`], and it is decided there rather than here so
/// that this and the pane badging a row cannot drift apart. In short: same major, install it;
/// new major, notify and wait, because the author is saying something does not carry over. A
/// beta is every build of `main` and is always taken — following the newest build continuously
/// is what asking for beta *is*.
///
/// A pinned driver is left alone entirely. Somebody rolled it back, and a controller that
/// cannot tell a build nobody has seen from one that has already been rejected must not be the
/// one deciding.
///
/// Says nothing at all when everything is current. A notification is for something a person
/// has to decide about, and "no news" is not one — see [`Runtime::notify_user`], which holds a
/// repeat back but cannot un-say a message that should not have been sent.
///
/// `linked_only` is the hourly look at drivers followed from GitHub — see `github`. The registry
/// is still asked once, at start, and no more: that is a decision about the catalog this change
/// does not revisit. A repository somebody linked is one they are pushing to, and waiting for
/// the next restart to see their own build arrive is the thing the link exists to stop.
fn check_for_updates(rt: &Arc<Mutex<Runtime>>, linked_only: bool) {
    use crate::driver::catalog::Update;

    let channel = crate::driver::catalog::Channel::configured();
    let followed = crate::driver::github::links().installed;
    if linked_only && followed.is_empty() {
        return;
    }
    let Ok(index) = crate::driver::catalog::catalog_for(channel) else {
        // Not a warning. A house on a network with no route out is a house that works, and a
        // controller that cannot reach the catalog has nothing wrong with it.
        tracing::info!("registry unreachable — not checking whether any driver is out of date");
        return;
    };
    let Ok(core) = semver::Version::parse(env!("CARGO_PKG_VERSION")) else {
        return;
    };

    // What to do about each installed driver, worked out with the lock held once and then
    // released: everything below this crosses the internet.
    let (dir, wanted): (std::path::PathBuf, Vec<(String, String, Update)>) = {
        let rt = rt.lock();
        let wanted = rt
            .available_drivers()
            .into_iter()
            .filter(|d| d.pinned.is_empty())
            .filter(|d| !linked_only || followed.contains_key(&d.driver_id))
            .filter_map(|d| {
                let release = index.get(&d.driver_id)?.newest()?;
                let update = release.update_from(&d.version, &d.commit, &core);
                update.is_offered().then_some((d.driver_id, d.name, update))
            })
            .collect();
        (rt.driver_dir(), wanted)
    };
    if wanted.is_empty() && linked_only {
        return;
    }
    if wanted.is_empty() {
        // Said over what actually loaded, and only over that.
        //
        // A package that will not parse contributes no driver, so this check was answering
        // about a set the failures had been silently dropped from — a controller that had just
        // failed to load both of its packages reported that every installed driver was
        // current, which is true of an empty set and worthless. The errors were three lines
        // higher and this line read as the verdict on them.
        let stuck = rt.lock().unloadable().to_vec();
        if stuck.is_empty() {
            tracing::info!("every installed driver is the build the {channel:?} catalog offers");
        } else {
            tracing::warn!(
                "{} package(s) here will not load, so nothing can be said about whether they \
                 are current: {}",
                stuck.len(),
                stuck.join(", ")
            );
        }
        return;
    }

    // One package carries several drivers, and installing it updates all of them. Without
    // this, a Hue package would be downloaded once per bulb it ships.
    let mut done: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    let mut waiting: Vec<(String, Update)> = Vec::new();
    for (driver_id, name, update) in wanted {
        if !update.is_automatic() {
            waiting.push((name, update));
            continue;
        }
        if done.contains(&driver_id) {
            continue;
        }
        let version = update.version().unwrap_or_default().to_string();
        // The fetch takes no runtime — see `fetch_for_install` — so nothing in the house
        // stops while somebody else's CDN answers.
        match crate::discovery::survey::fetch_for_install(
            &driver_id,
            channel,
            &dir,
            env!("CARGO_PKG_VERSION"),
            None,
        )
        .and_then(|fetched| rt.lock().install_fetched(fetched))
        {
            Ok(installed) => {
                // Named in the `driver` field as well as in the sentence: a line about a
                // driver that carries no attribution cannot be found from that driver.
                tracing::info!(driver = %driver_id, "updated {driver_id} to {version}");
                done.extend(installed);
            }
            // Loud, but not fatal: the rest of the drivers still get their turn, and a house
            // whose update failed is a house running the build it was already running.
            Err(e) => rt
                .lock()
                .record_log_about(&name, None, "warn", format!("could not update {name}: {e}")),
        }
    }

    if done.len() > 1 || !done.is_empty() {
        rt.lock().notify_user(
            "drivers_updated",
            None,
            match done.len() {
                1 => "A driver was updated".to_string(),
                n => format!("{n} drivers were updated"),
            },
            "Their new builds are running now.",
        );
    }

    // And what would not go on its own. Named rather than counted where there is one of them:
    // "2 drivers need attention" sends somebody through a list to find out which two.
    if !waiting.is_empty() {
        let blocked = waiting
            .iter()
            .filter(|(_, u)| matches!(u, Update::Blocked { .. }))
            .count();
        rt.lock().notify_user(
            "driver_updates",
            None,
            match waiting.as_slice() {
                [(name, _)] => format!("{name} has an update waiting"),
                _ => format!("{} drivers have updates waiting", waiting.len()),
            },
            if blocked == waiting.len() {
                "They need a newer core than this controller is running."
            } else {
                "Open the Drivers page to read what changed and install them."
            },
        );
    }
}

/// What a pump pass could not do, said once each.
///
/// A device that has stopped answering fails every command queued for it, and the failure is
/// the same sentence every time — a television that lost its certificate produced twelve
/// identical handshake warnings in one millisecond, which says nothing the first one did not.
///
/// One call rather than a log line beside a `record_log`: since [`crate::log`], recording a
/// line *is* putting it on stderr, so the pair that used to be "tell the terminal, tell the
/// page" printed everything twice.
fn report_transport(rt: &Mutex<Runtime>, problems: Vec<crate::transport::Problem>) {
    let mut said = std::collections::BTreeSet::new();
    for problem in problems {
        if said.insert((problem.device, problem.what.clone())) {
            // With the device rather than about it in words: `record_log` files a line under
            // whichever driver owns the device, so a handshake that failed is on the panel's
            // Logs tab instead of in a system pile that names no driver at all.
            rt.lock().record_log(
                problem.device,
                "warn",
                format!("transport: {}", problem.what),
            );
        }
    }
}

/// Carry out what a request queued, then write down anything it changed.
///
/// Both halves are easy to forget from a handler that frames its own response, and both fail
/// quietly. Without the pump, a caller that turns a light on and reads it straight back sees
/// the old value. Without the save, a device paired through that handler stays paired only
/// until the next restart — and on HomeKit, which allows one controller, the way back from a
/// lost long-term key is a factory reset of the accessory.
///
/// The order matters: adopting a device runs its `on_bind`, and what that reads back is part
/// of what should survive.
pub(crate) fn settle(
    rt: &Arc<Mutex<Runtime>>,
    io: &Arc<Mutex<crate::transport::Io>>,
    store: Option<&Arc<Mutex<crate::house::store::Store>>>,
    persist: bool,
) {
    // The request has decided what should happen; this is where it happens. `pump` takes and
    // releases the runtime lock itself, so a press waiting on a slow device does not stop the
    // rest of the house from being served meanwhile.
    if rt.lock().outbox_len() > 0 {
        report_transport(rt, crate::transport::pump(rt, io));
    }

    if persist {
        // A device renamed or a room created changes what the views show without changing any
        // device state, so it would not have bumped the revision by itself.
        rt.lock().touched();
    }

    if persist && let Some(store) = store {
        let (mut rt, store) = (rt.lock(), store.lock());
        if let Err(e) = rt.save(&store) {
            // Losing a pairing key silently is the failure this whole path exists to avoid,
            // so it is said out loud even though the request itself succeeded.
            tracing::error!(
                "could not save the project — changes will not survive a restart: {e:#}"
            );
        }
        // What this request just changed, written now rather than at the next background pass. The
        // background thread would get to it, but a person watching the history pane after
        // pressing a button should see the press, not a gap.
        let entries = rt.take_journal();
        if !entries.is_empty()
            && let Err(e) = store.record(&entries)
        {
            tracing::error!("history: {e:#}");
        }
    }
}

// ---------------------------------------------------------------------------------------
// What was asked for
// ---------------------------------------------------------------------------------------

/// Where a request said it came from.
///
/// Defaults to `Ui`, because that is what a caller that did not say is: something clicked a
/// control. A voice turn knows it is voice and says so. Read once and used twice — as the cause
/// the runtime journals and as the surface the intent log stores — because they are two records
/// of the same act, and the miner weighs them against each other.
fn surface_of(req: &Value) -> crate::runtime::Surface {
    req.get("surface")
        .and_then(Value::as_str)
        .map(crate::runtime::Surface::from_tag)
        .filter(|s| *s != crate::runtime::Surface::Unknown)
        .unwrap_or(crate::runtime::Surface::Ui)
}

/// Write one tool call into the intent log.
///
/// Called on both call paths, after the call ran, with whatever the call answered. It is the only
/// writer: recording intent inside the handlers would mean sixteen places to forget, and recording
/// it *before* the call would lose the outcome, which is the half worth having.
///
/// `said` and `surface` ride on the request body because core does not have them — by the time a
/// call arrives, an utterance is already arguments. A caller that sends neither still gets the
/// target and the outcome, which is enough to mine; the sentence only makes the finding readable.
///
/// Failures here are swallowed. A house that stops answering because it could not write a log line
/// about answering is worse than a gap in the log.
fn record_intent(
    store: Option<&crate::house::store::Store>,
    call: &ai::ToolCall,
    result: &Value,
    room: Option<u32>,
    req: &Value,
) {
    let Some(store) = store else { return };
    let said = req.get("said").and_then(Value::as_str).unwrap_or_default();
    let mut intent = ai::intent_of(call, result, room, said, surface_of(req).tag());
    // Who asked, and from what. Recorded here rather than inside `intent_of` because this is the
    // one function that has the request — and because a refused request writes an intent and no
    // event at all, which makes this the only row saying who wanted the thing that did not happen.
    let by = crate::runtime::By::from_request(req);
    intent.person = by.person.unwrap_or_default();
    intent.origin = by.origin.unwrap_or_default();
    if let Err(e) = store.record_intent(&intent) {
        tracing::error!("history: could not record the intent: {e:#}");
    }
    record_tool_audit(store, call, result, surface_of(req).tag());
}

/// The assistant tool path is deliberately separate from the configurator routes, so capture
/// its automation changes here rather than relying on each handler to remember a second writer.
/// The full input and response are retained as structured audit detail: they are the evidence of
/// what was requested and what verification actually said, not an LLM's paraphrase of either.
fn record_tool_audit(
    store: &crate::house::store::Store,
    call: &ai::ToolCall,
    result: &Value,
    source: &str,
) {
    // A successful evidence-backed proposal is recorded inside `insight::propose`, where its
    // measured support and replay are available. Keep this wrapper for refusals, whose reason is
    // otherwise the only trace of a failed hypothesis, but do not write a thinner duplicate.
    if call.name == "propose_automation" && result.get("error").is_none() {
        return;
    }
    let phase = match call.name.as_str() {
        "propose_automation" => "proposed",
        "verify_automation" => "verified",
        "preview_automation" => "previewed",
        "create_automation" => "activated",
        "update_automation" => "changed",
        "toggle_automation" => match call.arguments.get("enabled").and_then(Value::as_bool) {
            Some(true) => "enabled",
            Some(false) => "disabled",
            None => "changed",
        },
        "delete_automation" => "removed",
        _ => return,
    };
    let automation = result
        .get("automation")
        .and_then(Value::as_u64)
        .or_else(|| call.arguments.get("automation").and_then(Value::as_u64))
        .map(|id| id as u32);
    let suggestion = result
        .get("routine")
        .and_then(Value::as_i64)
        .or_else(|| call.arguments.get("suggestion").and_then(Value::as_i64));
    let name = call
        .arguments
        .get("name")
        .and_then(Value::as_str)
        .or_else(|| call.arguments.get("automation").and_then(Value::as_str))
        .unwrap_or_default();
    let outcome = if result.get("error").is_some() {
        "refused"
    } else {
        result
            .get("verification")
            .and_then(|v| v.get("status"))
            .and_then(Value::as_str)
            .unwrap_or("ok")
    };
    record_automation_audit(
        Some(store),
        phase,
        source,
        automation,
        suggestion,
        name,
        outcome,
        json!({ "tool": call.name, "arguments": call.arguments, "result": result }),
    );
}

/// Best-effort persistence for the decision trail. A control action that succeeded must stay a
/// success if a worn SD card cannot append its explanation; the error is still visible in core's
/// log so it is never silently mistaken for a clean trail.
fn record_automation_audit(
    store: Option<&crate::house::store::Store>,
    phase: &str,
    source: &str,
    automation: Option<u32>,
    suggestion: Option<i64>,
    name: &str,
    outcome: &str,
    detail: Value,
) {
    let Some(store) = store else { return };
    if let Err(e) = store.record_automation_audit(
        phase, source, automation, suggestion, name, outcome, &detail,
    ) {
        tracing::error!("automation audit: {e:#}");
    }
}

// ---------------------------------------------------------------------------------------
// Response framing
// ---------------------------------------------------------------------------------------
//
// `route` answers every request the same way: 200, one JSON object. These are for the
// handlers that cannot — today that is [`crate::api::mcp`], which has to answer a notification
// with no body at all and a batch with an array.

/// Which picture `GET /artwork?binding=..&i=..` means, or `None` if that is not a picture.
///
/// The index is into the binding's own `app_icons` — a `media_player` contract state, not
/// anything Roku-shaped. A driver that knows where its artwork lives reports the URLs; this
/// is the only place they are dereferenced, and a client can only ask for one *by position*
/// in a list the device itself supplied. That is deliberate: an endpoint that fetched a URL
/// the caller handed it would be an open proxy into the LAN, pointed at anything.
pub fn artwork_url(rt: &Runtime, binding: u32, index: usize) -> Option<String> {
    let state = rt.state_of(binding)?;
    // Two kinds of picture reach this, and they are asked for the same way. A player publishes a
    // list of channel icons and the caller names a position in it; a media output has exactly one
    // picture — the cover of what is playing — and the caller names nothing.
    //
    // Serving it through the controller rather than letting a screen fetch it is the point: the
    // artwork lives on the media server, and a television in a bedroom should not need to be able
    // to reach that, or to hold a credential for it, to draw a sleeve.
    let url = match state.get("app_icons") {
        Some(icons) => icons.as_array()?.get(index)?.as_str()?.trim().to_string(),
        None => state.get("artwork")?.as_str()?.trim().to_string(),
    };
    // Drivers report artwork on the device; nothing here should be reaching the internet, and
    // an empty entry means "this one has no picture" — an HDMI input, a bare tuner.
    (!url.is_empty() && url.starts_with("http://")).then_some(url)
}

/// Artwork already fetched, so the second screen to ask does not go out for it again.
///
/// A house has several screens and they all draw the same rail. Without this, opening a room on
/// the OSD and on a phone is two fetches per tile, every time either of them is opened — thirty
/// of them at once for a shelf, out over the internet for a catalog icon, and off a streaming box
/// on the LAN for the rest. Browsers cache it too, but a Pi's does not survive a reboot and a
/// phone's does not help the Pi.
///
/// In memory rather than on disk. What it has to survive is a screen being opened, not the
/// controller being restarted, and a restart refetching thirty small images once is not worth a
/// cache directory to keep tidy, invalidate and ship.
static ARTWORK: std::sync::OnceLock<Mutex<std::collections::HashMap<String, Artwork>>> =
    std::sync::OnceLock::new();

#[derive(Clone)]
struct Artwork {
    at: std::time::Instant,
    mime: String,
    bytes: Vec<u8>,
}

/// Long enough that nothing refetches in normal use, short enough that a logo somebody re-issued
/// arrives without anyone being told to restart a controller.
const ARTWORK_TTL: std::time::Duration = std::time::Duration::from_secs(7 * 24 * 60 * 60);

/// Bounded so a house with a rack of boxes cannot grow this without limit. Well above the few
/// hundred distinct pictures any real house has, and the oldest goes first when it is reached.
const ARTWORK_MAX: usize = 512;

fn artwork_cached(url: &str) -> Option<(String, Vec<u8>)> {
    let cache = ARTWORK.get_or_init(Default::default).lock();
    let hit = cache.get(url)?;
    (hit.at.elapsed() < ARTWORK_TTL).then(|| (hit.mime.clone(), hit.bytes.clone()))
}

fn artwork_store(url: &str, mime: &str, bytes: &[u8]) {
    let mut cache = ARTWORK.get_or_init(Default::default).lock();
    if cache.len() >= ARTWORK_MAX
        && let Some(oldest) = cache
            .iter()
            .min_by_key(|(_, v)| v.at)
            .map(|(k, _)| k.clone())
    {
        cache.remove(&oldest);
    }
    cache.insert(
        url.to_string(),
        Artwork {
            at: std::time::Instant::now(),
            mime: mime.to_string(),
            bytes: bytes.to_vec(),
        },
    );
}

/// Serve one piece of artwork, fetched by the controller.
///
/// The point of it being here at all: the browser is not necessarily on the same network as
/// the device, and it should not need to be. Core can already reach everything it controls,
/// so it fetches the picture and hands it on. Nothing about this is Roku-specific — any
/// `media_player` that reports `app_icons` is served the same way.
async fn artwork_route(
    axum::extract::State(app): axum::extract::State<App>,
    axum::extract::Query(q): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    let binding = q.get("binding").and_then(|b| b.parse::<u32>().ok());
    let index = q
        .get("i")
        .and_then(|i| i.parse::<usize>().ok())
        .unwrap_or(0);
    // The other kind of artwork: a service the *catalog* has a picture for, asked for by name.
    //
    // It comes first when both are given, and that ordering is the point. A rail draws one tile
    // per *service*, and a service's picture must not change with whichever box in the rack
    // happens to have it — a Roku serves its own channel art, an Apple TV its own, and a VIZIO
    // none at all, so a house that took the picture off the player drew a different Netflix in
    // every room. The catalog is the one place that knows a service rather than a box.
    //
    // A device's own artwork is still the fallback, and still earns its place: it is all there is
    // for a sideloaded player or a regional channel the catalog has never seen.
    //
    // Not an open proxy either way. What a caller supplies is a service's name and a position in
    // a list some device published; the URLs are ours and the device's, never theirs.
    let app_name = q.get("app").cloned();
    // The third kind: the *make*. A Roku's own logo, from the driver's manifest — see
    // `DriverMeta::icon`, which holds a link to the maker's published artwork and never a copy of
    // it. Distinct from `app` on purpose: a service is a fact about what is playing and a make is
    // a fact about the box, and a television showing Netflix wants the first while a tile standing
    // for the box itself wants the second.
    let driver_id = q.get("driver").cloned();

    let fetched = in_the_house(move || {
        // Resolve under the lock, fetch outside it. Holding the runtime across a network call
        // would stop the whole house every time a slow device is asked for a picture.
        let published = app_name
            .as_deref()
            .and_then(|name| app.rt.lock().app_catalog().icon(name).map(str::to_string))
            .or_else(|| {
                driver_id.as_deref().and_then(|id| {
                    app.rt
                        .lock()
                        .manifest_of_driver(id)
                        .map(|m| m.driver.icon.trim().to_string())
                        .filter(|icon| !icon.is_empty())
                })
            });
        let (url, published) = match published {
            Some(url) => (url, true),
            None => (
                binding.and_then(|b| artwork_url(&app.rt.lock(), b, index))?,
                false,
            ),
        };
        if let Some((mime, bytes)) = artwork_cached(&url) {
            return Some(Ok((200, mime, bytes)));
        }
        let got = match published {
            true => crate::transport::Http::fetch_published_binary(&url),
            false => crate::transport::Http::fetch_binary(&url),
        };
        // Only a 200 is kept. Caching a 404 for a week would outlive the reason for it — a box
        // that was rebooting, a logo not published yet — and there is nothing to serve from it
        // anyway.
        if let Ok((200, mime, bytes)) = &got {
            artwork_store(&url, mime, bytes);
        }
        Some(got)
    })
    .await;

    let Some(result) = fetched else {
        return cors(
            (
                axum::http::StatusCode::NOT_FOUND,
                [(axum::http::header::CONTENT_TYPE, "text/plain")],
                "no artwork there",
            )
                .into_response(),
        );
    };

    match result {
        Ok((200, mime, bytes)) => cors(
            (
                [
                    (axum::http::header::CONTENT_TYPE, mime),
                    // A channel logo changes about as often as the channel is renamed. Let the
                    // browser keep it, so opening a remote is one request rather than twenty.
                    (
                        axum::http::header::CACHE_CONTROL,
                        "public, max-age=86400".to_string(),
                    ),
                ],
                bytes,
            )
                .into_response(),
        ),
        Ok((status, _, _)) => cors(
            (
                axum::http::StatusCode::BAD_GATEWAY,
                format!("device answered {status}"),
            )
                .into_response(),
        ),
        Err(e) => cors((axum::http::StatusCode::BAD_GATEWAY, e).into_response()),
    }
}

/// One camera's picture, now. See [`crate::house::camera`].
///
/// A screen names a binding and never a URL — the same rule as `/artwork`, so this is not a way
/// to fetch arbitrary things off the LAN. Not cached: a screen showing a camera reloads this to
/// stay live, and a cached frame is a still of something that has moved on.
async fn camera_snapshot_route(
    axum::extract::State(app): axum::extract::State<App>,
    axum::extract::Query(q): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> axum::response::Response {
    let binding = q.get("binding").and_then(|b| b.parse::<u32>().ok());
    let url = binding.and_then(|b| crate::house::camera::snapshot(&app.rt.lock(), b));
    picture(in_the_house(move || url.map(|source| crate::house::camera::fetch(&source))).await)
}

/// The picture that goes with a notification: the one taken when it was raised, or — if that
/// fetch has not finished or never worked — the camera as it is now.
async fn notification_image_route(
    axum::extract::State(app): axum::extract::State<App>,
    axum::extract::Query(q): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> axum::response::Response {
    let Some(id) = q.get("id").and_then(|id| id.parse::<u64>().ok()) else {
        return picture(None);
    };
    if let Some(kept) = crate::house::camera::kept(id) {
        return picture(Some(Ok(kept)));
    }
    let url = {
        let rt = app.rt.lock();
        rt.notifications(true)
            .into_iter()
            .find(|n| n.id == id)
            .and_then(|n| n.camera)
            .and_then(|b| crate::house::camera::snapshot(&rt, b))
    };
    picture(in_the_house(move || url.map(|source| crate::house::camera::fetch(&source))).await)
}

fn picture(got: Option<Result<(String, Vec<u8>), String>>) -> axum::response::Response {
    use axum::response::IntoResponse;
    cors(match got {
        Some(Ok((mime, bytes))) => (
            [
                (axum::http::header::CONTENT_TYPE, mime),
                (axum::http::header::CACHE_CONTROL, "no-store".to_string()),
            ],
            bytes,
        )
            .into_response(),
        Some(Err(e)) => (axum::http::StatusCode::BAD_GATEWAY, e).into_response(),
        None => (axum::http::StatusCode::NOT_FOUND, "no picture there").into_response(),
    })
}

/// Start a scan on its own thread, unless one is already running.
///
/// Everything slow happens with no lock held: the runtime is locked briefly to work out what
/// to listen for, released for the listening, and locked again to match what came back.
/// Returns whether this call is what started it.
fn start_scan(
    rt: &Arc<Mutex<Runtime>>,
    survey: &Arc<Mutex<crate::discovery::survey::SurveyCache>>,
    beta: bool,
) -> bool {
    start_scan_with(rt, survey, beta, false)
}

/// `background` says this scan is the timer's rather than a person's: it may reuse a recently
/// fetched catalog, where somebody who pressed Scan is owed a fresh one.
fn start_scan_with(
    rt: &Arc<Mutex<Runtime>>,
    survey: &Arc<Mutex<crate::discovery::survey::SurveyCache>>,
    beta: bool,
    background: bool,
) -> bool {
    let cached = {
        let mut cache = survey.lock();
        if cache.scanning {
            return false;
        }
        cache.scanning = true;
        cache
            .catalog
            .as_ref()
            .filter(|_| background)
            .filter(|(at, _)| at.elapsed() < crate::discovery::survey::CATALOG_TTL)
            .map(|(_, index)| index.clone())
    };

    let rt = Arc::clone(rt);
    let survey = Arc::clone(survey);
    std::thread::spawn(move || {
        let channel = if beta {
            crate::driver::catalog::Channel::Beta
        } else {
            crate::driver::catalog::Channel::Stable
        };
        // No catalog is not an error. A controller with no internet still surveys, and still
        // matches whatever it already has installed — and since the meta-query asks the network
        // what it is advertising rather than asking the catalog what to look for, it still
        // *finds* things too.
        let fetched = cached.is_none();
        let index = cached.unwrap_or_else(|| {
            crate::driver::catalog::fetch_index(&channel.url()).unwrap_or_else(|e| {
                tracing::warn!("registry unreachable, surveying with installed drivers only: {e}");
                crate::driver::catalog::Index {
                    schema: crate::driver::catalog::SUPPORTED_SCHEMA,
                    generated: String::new(),
                    drivers: Vec::new(),
                }
            })
        });

        let (mdns, ssdp, probes, udp) = { rt.lock().survey_targets(&index) };
        let raw = crate::discovery::survey::scan(&mdns, &ssdp, &probes, &udp);
        let found = { rt.lock().describe_scan(&index, raw) };

        // Read once, off the runtime, before the cache lock: which addresses the house already
        // reaches something at.
        let in_project = { rt.lock().addresses_in_project() };

        let (announce, changed) = {
            let mut cache = survey.lock();
            // Anything deleted since the last scan is on the network with nothing driving it,
            // which is the definition of something to discover. Offer it again.
            cache.forget_removed(&in_project);
            let announce = cache
                .newly_actionable(&found, &in_project)
                .iter()
                .map(|s| (s.name.clone(), s.address.clone(), describe_offer(s)))
                .collect::<Vec<_>>();
            // Folded in rather than assigned, and it reports whether anything a person would
            // see actually moved — waking every screen in the house every two minutes to
            // redraw the same four rows is a busy loop with extra steps.
            let changed = cache.merge(found);
            if fetched {
                cache.catalog = Some((std::time::Instant::now(), index));
            }
            cache.finished_at = Some(std::time::Instant::now());
            cache.scanning = false;
            (announce, changed)
        };

        // Where each device is now. Done every scan, not only when something looks broken: the
        // identity has to be learned while a device is still answering where it is expected, or
        // there is nothing to match it by once it has moved.
        {
            let seen = { survey.lock().found.clone() };
            let mut rt = rt.lock();
            for (device, was, now) in rt.follow_addresses(&seen) {
                tracing::info!(device, "moved from {was} to {now}");
            }
        }

        // After the survey lock is released, never under both: `describe_scan` takes the
        // runtime and this takes it again, and holding the cache across that is how a scan
        // ends up waiting on the house.
        if changed || !announce.is_empty() || !in_project.is_empty() {
            let mut rt = rt.lock();
            for (name, address, offer) in announce {
                rt.notify_about("device_found", &address, format!("Found {name}"), offer);
            }
            // And withdraw anything still being said about a device that is now in the project.
            // Adoption withdraws its own prompt, but a device can arrive by import, by restore,
            // or from another screen — and a prompt raised before any of that has no other
            // moment to be told.
            for address in &in_project {
                rt.dismiss_about(address);
            }
            // What is on the network is a view like every other one: bump the revision and
            // every screen re-reads it off `/events`. Discovery used to be the one pane that
            // polled, which meant it was only live while somebody had it open — and a scan
            // that ran while they were on another tab reached them fifteen seconds late or
            // not at all.
            rt.touched();
        }
    });
    true
}

/// What a person can do about a thing that just turned up, in one sentence.
fn describe_offer(sighting: &crate::discovery::survey::Sighting) -> String {
    match (&sighting.installed, sighting.candidates.first()) {
        (Some(driver), _) => format!(
            "{} · {driver} is installed and can drive it.",
            sighting.address
        ),
        (None, Some(candidate)) => format!(
            "{} · {} would drive it, and is not installed yet.",
            sighting.address, candidate.name
        ),
        // Not reachable from the filter above, and cheaper to answer than to prove.
        (None, None) => sighting.address.clone(),
    }
}

/// A suggestion as the UI and the assistant see it.
///
/// The phrasing, the evidence, *and* the compiled rule. The rule goes out too because the whole
/// point of one automation format is that a person can open what the miner wrote in the same
/// editor as anything else and change it before agreeing to it.
fn suggestion_json(rt: &Runtime, s: &crate::house::insight::Suggestion) -> Value {
    json!({
        "id": s.id,
        "kind": s.kind,
        "summary": ai::describe(rt, &s.draft),
        "evidence": s.evidence,
        "support": s.support,
        "days": s.days,
        // Rounded: "83%" is a claim about the data, "82.7%" is a claim about the arithmetic.
        "confidence": (s.precision * 100.0).round() as i64,
        "doc": s.draft,
        // What the reviewer made of it. Shown in the configurator because an installer
        // debugging a detector wants to know which half of the pipeline made this decision —
        // and because "amended" means what is on offer is not quite what the arithmetic said.
        "review": s.review.tag(),
        "review_notes": s.review_notes,
        "spoken": s.spoken,
    })
}

/// A suggestion plus what it would have done. For the panes where somebody is deciding.
fn suggestion_with_replay(
    rt: &Runtime,
    store: &crate::house::store::Store,
    s: &crate::house::insight::Suggestion,
) -> Value {
    let mut out = suggestion_json(rt, s);
    let now = crate::house::automation::unix_now();
    if let Some(obj) = out.as_object_mut()
        && let Ok(replay) = crate::house::insight::replay(rt, store, &s.draft, now)
    {
        // "It would have run 31 times last month, 6 of them while something was playing" turns a
        // decision that rested on trust into one that rests on evidence.
        obj.insert(
            "replay".into(),
            serde_json::to_value(replay).unwrap_or(Value::Null),
        );
    }
    out
}

/// When anything was last put to the household. Zero if never, or if there is no store.
fn last_offer(store: Option<&Arc<Mutex<crate::house::store::Store>>>) -> i64 {
    store
        .and_then(|s| s.lock().meta("last_offer_at").ok().flatten())
        .and_then(|v| v.parse().ok())
        .unwrap_or(0)
}

/// A routine as the reviewer sees it: the rule, the evidence, and the devices it touches.
///
/// More than the household gets, and deliberately so. A reviewer's whole job is to notice what
/// the arithmetic could not — that the sensor is in a through-corridor, that the light is the only
/// one in a windowless room, that an existing rule already covers this — and none of that is
/// visible from a summary sentence.
fn for_review(
    rt: &Runtime,
    store: &crate::house::store::Store,
    s: &crate::house::insight::Suggestion,
) -> Value {
    let touches: Vec<Value> = mentioned_bindings(&s.draft)
        .into_iter()
        .filter_map(|b| {
            let binding = rt.project.binding(b)?;
            Some(json!({
                "name": binding.name,
                "kind": binding.proxy_type,
                "room": rt.project.room_of(b).and_then(|r| rt.project.room(r)).map(|r| r.title.clone()),
                // A sensor's kind is the single most useful field here: `motion` in a hallway
                // and `occupancy` in a sitting room deserve different answers.
                "sensor_kind": rt.contract_of(b).and_then(|c| c.cap("kind").as_str().map(str::to_string)),
                "state": rt.state_of(b),
            }))
        })
        .collect();

    let now = crate::house::automation::unix_now();
    json!({
        "id": s.id,
        "kind": s.kind,
        "rule": ai::describe(rt, &s.draft),
        "evidence": s.evidence,
        "support": s.support,
        "days": s.days,
        "confidence": (s.precision * 100.0).round() as i64,
        // The precision this particular routine had to clear, so a reviewer can see that a lock
        // was held to a different standard than a lamp rather than having to know it.
        "required_confidence":
            (crate::house::insight::risk_floor(rt, &s.draft) * 100.0).round() as i64,
        // What having it would actually have been like. The difference between "the pattern held"
        // and "you would have noticed this 31 times, 6 of them mid-film" — and the second is what
        // a reviewer can form an opinion about.
        "replay": crate::house::insight::replay(rt, store, &s.draft, now).ok(),
        "touches": touches,
        // What is already in place. Half of reviewing is noticing that a routine duplicates or
        // fights something the household already has.
        "existing_rules": rt
            .automations()
            .iter()
            .map(|a| json!({ "name": a.name, "enabled": a.enabled, "rule": ai::describe(rt, a) }))
            .collect::<Vec<_>>(),
        "doc": s.draft,
    })
}

/// Every binding a rule names, in the order a person would read them.
fn mentioned_bindings(a: &crate::house::automation::Automation) -> Vec<u32> {
    use crate::house::automation::{Action, Condition, Trigger};

    fn from_condition(c: &Condition, out: &mut Vec<u32>) {
        match c {
            Condition::State { binding, .. } => out.push(*binding),
            Condition::All { of } | Condition::Any { of } => {
                for c in of {
                    from_condition(c, out);
                }
            }
            Condition::Not { of } => from_condition(of, out),
            Condition::RoomLightsOff { .. }
            | Condition::RoomLightsAt { .. }
            | Condition::TimeRange { .. }
            | Condition::SunRange { .. } => {}
        }
    }

    let mut out = Vec::new();
    for t in &a.triggers {
        match t {
            Trigger::State { binding, .. }
            | Trigger::StateFor { binding, .. }
            | Trigger::Event { binding, .. } => out.push(*binding),
            Trigger::Time { .. } | Trigger::Sun { .. } => {}
        }
    }
    for c in &a.conditions {
        from_condition(c, &mut out);
    }
    for act in &a.actions {
        if let Action::Device { binding, .. } = act {
            out.push(*binding);
        }
    }
    out.dedup();
    out
}

/// The house, compactly, as background for a reviewer.
///
/// Rooms and what is in them, plus where the house is — enough to tell a hall from a sitting room
/// and to know whether "after dark" means anything here. Not the device state: a review is about
/// whether a routine is sensible, not about what the lamps are doing this second.
/// This controller's name: what somebody chose, or the machine's own.
///
/// Resolved on every read rather than written once at startup, so a controller whose store has
/// never been named still answers with something a person recognises — and so the answer cannot
/// drift from what `main` announced.
fn controller_name(store: Option<&Arc<Mutex<crate::house::store::Store>>>) -> String {
    store
        .and_then(|s| s.lock().meta(CONTROLLER_NAME).ok().flatten())
        .map(|n| n.trim().to_string())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(crate::discovery::default_controller_name)
}

fn house_settings_json(rt: &Runtime) -> Value {
    let minute = crate::house::clock::minute_of_day(crate::house::automation::unix_now());
    let sun = rt
        .project
        .position
        .map(|_| rt.sun_times_today())
        .unwrap_or((None, None));
    json!({
        "ok": true,
        "name": rt.project.settings.name,
        "description": rt.project.settings.description,
        "address": rt.project.settings.address,
        "dashboard": rt.project.settings.dashboard,
        "timezone": crate::house::clock::describe(),
        "timezone_configured": !rt.project.settings.timezone.trim().is_empty(),
        "position": rt.project.position,
        "local_time": format!("{:02}:{:02}", minute / 60, minute % 60),
        "sunrise": sun.0,
        "sunset": sun.1,
        "testing_mode": rt.testing_mode(),
        "counts": {
            "rooms": rt.project.rooms.len(),
            "devices": rt.project.devices.len(),
            "automations": rt.automations().len(),
            "scenes": rt.project.scenes.len(),
            "memories": rt.project.memories.len(),
        },
    })
}

fn house_digest(rt: &Runtime) -> Value {
    json!({
        "name": rt.project.settings.name,
        "description": rt.project.settings.description,
        "position": rt.project.position,
        "timezone": crate::house::clock::describe(),
        // Outside. A reviewer judging "warm the house when they get home" needs to know whether
        // the house can even tell it is cold — and a routine conditioned on weather the house
        // cannot see is a routine that will never fire.
        "outside": rt
            .project
            .bindings
            .iter()
            .find(|b| b.proxy_type == "weather")
            .map(|b| json!({ "name": b.name, "state": rt.state_of(b.id) })),
        "sun_today": {
            "sunrise": rt.sun_times_today().0,
            "sunset": rt.sun_times_today().1,
        },
        "rooms": rt.project.rooms.iter().map(|r| json!({
            "title": r.title,
            "floor": r.floor,
            "aliases": r.aliases,
            "labels": r.labels,
            // The installer's own notes about the room. Exactly the kind of thing that tells a
            // reviewer the "hall" is a through-route and the sensor there will see people at
            // three in the morning on their way to the kitchen.
            "description": r.context.description,
            "notes": r.context.notes,
            // What the house worked out and something approved, kept separate from what somebody
            // typed — a reviewer weighing a routine should know which of these it can argue with.
            "learned": r.context.learned,
            "devices": r.bindings.iter().filter_map(|b| {
                let binding = rt.project.binding(*b)?;
                let device = rt.project.device(binding.device)?;
                Some(json!({
                    "name": binding.name,
                    "kind": binding.proxy_type,
                    "aliases": device.context.aliases,
                    "description": device.context.description,
                    "notes": device.context.notes,
                    "facts": device.context.facts,
                    "sensor_kind": rt.contract_of(*b)
                        .and_then(|c| c.cap("kind").as_str().map(str::to_string)),
                }))
            }).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
    })
}

/// Turn a suggestion into a real rule.
///
/// Re-validates on the way through, because a suggestion mined three weeks ago may name a device
/// that has since been removed — and checks for a rule that already contradicts it, since
/// `MAX_CHAIN` protects the engine from a loop but not the household from a flickering hall.
fn accept_suggestion(rt: &mut Runtime, store: &crate::house::store::Store, id: i64) -> Value {
    let now = crate::house::automation::unix_now();
    let found = match crate::house::insight::pending(rt, store, now) {
        Ok(list) => list.into_iter().find(|s| s.id == id),
        Err(e) => return json!({ "error": e.to_string() }),
    };
    let Some(suggestion) = found else {
        record_automation_audit(
            Some(store),
            "accepted",
            "ui",
            None,
            Some(id),
            "",
            "refused",
            json!({ "error": "no suggestion waiting" }),
        );
        return json!({ "error": format!("no suggestion {id} is waiting") });
    };

    if let Some(clash) = crate::house::insight::conflicts(rt, &suggestion.draft)
        .into_iter()
        .next()
    {
        record_automation_audit(
            Some(store),
            "accepted",
            "ui",
            None,
            Some(id),
            &suggestion.draft.name,
            "refused",
            json!({ "conflict": clash }),
        );
        return json!({
            "error": format!(
                "that would fight an existing rule, `{clash}` — disable or edit that one first"
            )
        });
    }

    match rt.add_automation(suggestion.draft.clone()) {
        Ok(automation) => {
            // Marked accepted rather than deleted: the fingerprint has to stay, or the next
            // mining run finds the same pattern and offers it again.
            if let Err(e) = store.set_suggestion_status(id, "accepted", 0) {
                tracing::error!("insight: accepted a suggestion but could not record it: {e:#}");
            }
            let name = rt
                .automation(automation)
                .map(|a| a.name.clone())
                .unwrap_or_default();
            record_automation_audit(
                Some(store),
                "accepted",
                "ui",
                Some(automation),
                Some(id),
                &name,
                "ok",
                json!({ "summary": ai::describe(rt, rt.automation(automation).expect("just added")) }),
            );
            json!({
                "ok": true,
                "automation": automation,
                "summary": ai::describe(rt, rt.automation(automation).expect("just added")),
            })
        }
        Err(problems) => {
            record_automation_audit(
                Some(store),
                "accepted",
                "ui",
                None,
                Some(id),
                &suggestion.draft.name,
                "refused",
                json!({ "problems": problems }),
            );
            json!({ "error": problems.join("; ") })
        }
    }
}

fn scheduled_task_json(rt: &Runtime, task: &crate::house::scheduled::ScheduledTask) -> Value {
    let mut value = serde_json::to_value(task).unwrap_or_else(|_| json!({ "id": task.id }));
    if let Some(object) = value.as_object_mut() {
        object.insert(
            "room_title".into(),
            json!(
                rt.project
                    .room(task.room)
                    .map(|room| room.title.as_str())
                    .unwrap_or("Unknown room")
            ),
        );
        object.insert(
            "in_seconds".into(),
            json!(task.due.saturating_sub(rt.now()).max(0)),
        );
    }
    value
}

fn scheduled_tasks_json(rt: &Runtime) -> Vec<Value> {
    rt.scheduled_tasks()
        .iter()
        .map(|task| scheduled_task_json(rt, task))
        .collect()
}

fn requested_room(rt: &Runtime, req: &Value) -> Result<crate::house::project::RoomId, String> {
    let value = req
        .get("room")
        .or_else(|| req.get("room_id"))
        .ok_or_else(|| "room is required".to_string())?;
    if let Some(room) = value.as_u64().and_then(|room| u32::try_from(room).ok()) {
        return rt
            .project
            .room(room)
            .map(|_| room)
            .ok_or_else(|| format!("no room {room}"));
    }
    let room = value
        .as_str()
        .ok_or_else(|| "room must be a room id or name".to_string())?;
    ai::resolve_room(&rt.project, room).map_err(|error| error.to_string())
}

fn parse_local_clock(value: &str) -> Result<(u32, u32), String> {
    let compact = value.trim().to_ascii_lowercase().replace(' ', "");
    let (clock, meridiem) = if let Some(clock) = compact.strip_suffix("am") {
        (clock, Some(false))
    } else if let Some(clock) = compact.strip_suffix("pm") {
        (clock, Some(true))
    } else {
        (compact.as_str(), None)
    };
    let (hour, minute) = match clock.split_once(':') {
        Some((hour, minute)) => (hour, minute),
        None => (clock, "0"),
    };
    let mut hour = hour
        .parse::<u32>()
        .map_err(|_| "time must look like 07:30 or 9am".to_string())?;
    let minute = minute
        .parse::<u32>()
        .map_err(|_| "time must look like 07:30 or 9am".to_string())?;
    if minute > 59 {
        return Err("time minute must be between 00 and 59".into());
    }
    match meridiem {
        Some(pm) if (1..=12).contains(&hour) => {
            hour = (hour % 12) + if pm { 12 } else { 0 };
        }
        Some(_) => return Err("12-hour times must use an hour from 1 to 12".into()),
        None if hour > 23 => return Err("time hour must be between 0 and 23".into()),
        None => {}
    }
    Ok((hour, minute))
}

fn requested_due(rt: &Runtime, req: &Value) -> Result<i64, String> {
    if let Some(due) = req.get("due").and_then(Value::as_i64) {
        return Ok(due);
    }
    if let Some(seconds) = req
        .get("after_seconds")
        .or_else(|| req.get("seconds"))
        .and_then(Value::as_u64)
        .and_then(|seconds| u32::try_from(seconds).ok())
    {
        return Ok(rt.now().saturating_add(i64::from(seconds)));
    }
    if let Some(at) = req.get("at").and_then(Value::as_str) {
        let (hour, minute) = parse_local_clock(at)?;
        return crate::house::clock::next_local_time(rt.now(), hour, minute)
            .ok_or_else(|| format!("could not resolve the next local time for {at}"));
    }
    Err("provide `at`, `due`, or `after_seconds`".into())
}

fn requested_alarm_sound(
    req: &Value,
    default: &str,
) -> Result<crate::house::scheduled::AlarmSound, String> {
    use crate::house::scheduled::AlarmSound;
    if let Some(media) = req.get("media") {
        return Ok(AlarmSound::Media {
            media: crate::house::scheduled::source_from_value(media)?,
        });
    }
    Ok(AlarmSound::BuiltIn {
        sound: req
            .get("sound")
            .and_then(Value::as_str)
            .unwrap_or(default)
            .trim()
            .to_ascii_lowercase(),
    })
}

pub(super) fn create_alarm(
    rt: &mut Runtime,
    req: &Value,
    surface: crate::runtime::Surface,
) -> Value {
    use crate::house::scheduled::{DEFAULT_SNOOZE_SECONDS, ScheduledTaskKind};
    let room = match requested_room(rt, req) {
        Ok(room) => room,
        Err(error) => return json!({ "error": error }),
    };
    let due = match requested_due(rt, req) {
        Ok(due) => due,
        Err(error) => return json!({ "error": error }),
    };
    let sound = match requested_alarm_sound(req, "classic") {
        Ok(sound) => sound,
        Err(error) => return json!({ "error": error }),
    };
    let volume = req.get("volume").and_then(Value::as_u64).unwrap_or(70);
    let Some(volume) = u8::try_from(volume).ok() else {
        return json!({ "error": "volume must be between 0 and 100" });
    };
    let snooze_seconds = req
        .get("snooze_seconds")
        .and_then(Value::as_u64)
        .and_then(|value| u32::try_from(value).ok())
        .unwrap_or(DEFAULT_SNOOZE_SECONDS);
    let owner = req.get("owner").and_then(Value::as_str).unwrap_or_default();
    let default_label = match &sound {
        crate::house::scheduled::AlarmSound::Media { media } if !media.title.is_empty() => {
            media.title.as_str()
        }
        _ => "Alarm",
    };
    let label = req
        .get("label")
        .and_then(Value::as_str)
        .unwrap_or(default_label);
    match rt.add_scheduled_task(
        due,
        room,
        owner.into(),
        label.into(),
        ScheduledTaskKind::Alarm {
            sound,
            volume,
            snooze_seconds,
        },
        surface,
    ) {
        Ok(task) => json!({ "ok": true, "task": scheduled_task_json(rt, &task) }),
        Err(problems) => json!({ "error": problems.join("; "), "problems": problems }),
    }
}

pub(super) fn create_countdown(
    rt: &mut Runtime,
    req: &Value,
    surface: crate::runtime::Surface,
) -> Value {
    use crate::house::scheduled::ScheduledTaskKind;
    let room = match requested_room(rt, req) {
        Ok(room) => room,
        Err(error) => return json!({ "error": error }),
    };
    let Some(seconds) = req
        .get("seconds")
        .or_else(|| req.get("after_seconds"))
        .and_then(Value::as_u64)
        .and_then(|value| u32::try_from(value).ok())
    else {
        return json!({ "error": "seconds is required" });
    };
    let sound = match requested_alarm_sound(req, "digital") {
        Ok(sound) => sound,
        Err(error) => return json!({ "error": error }),
    };
    let volume = req.get("volume").and_then(Value::as_u64).unwrap_or(70);
    let Some(volume) = u8::try_from(volume).ok() else {
        return json!({ "error": "volume must be between 0 and 100" });
    };
    let owner = req.get("owner").and_then(Value::as_str).unwrap_or_default();
    let label = req.get("label").and_then(Value::as_str).unwrap_or("Timer");
    match rt.add_scheduled_task(
        rt.now().saturating_add(i64::from(seconds)),
        room,
        owner.into(),
        label.into(),
        ScheduledTaskKind::Timer { sound, volume },
        surface,
    ) {
        Ok(task) => json!({ "ok": true, "task": scheduled_task_json(rt, &task) }),
        Err(problems) => json!({ "error": problems.join("; "), "problems": problems }),
    }
}

fn requested_sleep_target(
    req: &Value,
) -> Result<Option<crate::house::scheduled::SleepTarget>, String> {
    use crate::house::scheduled::SleepTarget;
    let Some(value) = req.get("target") else {
        return Ok(None);
    };
    let target = match value.as_str() {
        Some("whole_room") => SleepTarget::WholeRoom,
        Some("media") => SleepTarget::Media,
        Some("lights") => SleepTarget::Lights,
        Some("devices") => SleepTarget::Devices {
            bindings: req
                .get("bindings")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_u64)
                .filter_map(|value| u32::try_from(value).ok())
                .collect(),
        },
        Some(other) => return Err(format!("unknown sleep target `{other}`")),
        None => serde_json::from_value(value.clone())
            .map_err(|error| format!("invalid sleep target: {error}"))?,
    };
    Ok(Some(target))
}

pub(super) fn create_sleep_timer(
    rt: &mut Runtime,
    store: Option<&crate::house::store::Store>,
    req: &Value,
    surface: crate::runtime::Surface,
) -> Value {
    use crate::house::scheduled::{ScheduledTaskKind, SleepTarget};
    let room = match requested_room(rt, req) {
        Ok(room) => room,
        Err(error) => return json!({ "error": error }),
    };
    let Some(seconds) = req
        .get("seconds")
        .or_else(|| req.get("after_seconds"))
        .and_then(Value::as_u64)
        .and_then(|value| u32::try_from(value).ok())
    else {
        return json!({ "error": "seconds is required" });
    };
    let owner = req.get("owner").and_then(Value::as_str).unwrap_or_default();
    let requested = match requested_sleep_target(req) {
        Ok(target) => target,
        Err(error) => return json!({ "error": error }),
    };
    let mut preferences = store
        .and_then(|store| store.load_sleep_preferences().ok())
        .unwrap_or_default();
    let target = requested
        .clone()
        .or_else(|| preferences.get(owner, room).cloned())
        .unwrap_or(SleepTarget::WholeRoom);
    let target = crate::house::scheduled::sanitize_sleep_target(rt, room, &target);
    let label = req
        .get("label")
        .and_then(Value::as_str)
        .unwrap_or("Sleep timer");
    match rt.add_scheduled_task(
        rt.now().saturating_add(i64::from(seconds)),
        room,
        owner.into(),
        label.into(),
        ScheduledTaskKind::Sleep {
            target: target.clone(),
        },
        surface,
    ) {
        Ok(task) => {
            // No explicit choice means no preference write was needed; report success rather than
            // making clients treat the remembered/default path as a persistence failure.
            let mut preference_saved = true;
            if requested.is_some() {
                preferences.set(owner, room, target);
                preference_saved = store
                    .map(|store| store.save_sleep_preferences(&preferences).is_ok())
                    .unwrap_or(true);
            }
            json!({
                "ok": true,
                "task": scheduled_task_json(rt, &task),
                "preference_saved": preference_saved,
            })
        }
        Err(problems) => json!({ "error": problems.join("; "), "problems": problems }),
    }
}

fn automations_json(rt: &Runtime) -> Vec<Value> {
    rt.automations()
        .iter()
        .map(|a| {
            json!({
                "id": a.id,
                "name": a.name,
                "enabled": a.enabled,
                "summary": ai::describe(rt, a),
                "runs": a.runs,
                "last_run": a.last_run,
                "created_by": a.created_by,
                // The rule itself, so the editor can reopen what was saved rather than a
                // rendering of it. One document, however it was authored.
                "doc": a,
            })
        })
        .collect()
}

/// Everything webui draws, in one request.
fn snapshot(rt: &Runtime) -> Value {
    let rooms: Vec<Value> = rt
        .project
        .rooms
        .iter()
        .map(|r| {
            let devices: Vec<Value> = r
                .bindings
                .iter()
                .filter_map(|b| {
                    let binding = rt.project.binding(*b)?;
                    let state = rt.state_of(*b);
                    let contract = rt.contract_of(*b);
                    let proxy = rt.proxies.get(&binding.proxy_type);
                    let dummy = rt.testing_mode()
                        || rt.project.device(binding.device).is_some_and(|device| {
                            device.simulation.is_some() || device.driver_id.starts_with("dummy.")
                        });
                    // "Active" is what makes the dot light up: on, or detecting something.
                    let active = state.is_some_and(|s| {
                        s.get("on").and_then(Value::as_bool).unwrap_or(false)
                            || s.get("detected").and_then(Value::as_bool).unwrap_or(false)
                            || s.get("level").and_then(Value::as_u64).unwrap_or(0) > 0
                    });
                    Some(json!({
                        "id": binding.id,
                        // The device behind it. A Roku TV is one box with two bindings — a
                        // remote that drives both has no other way to know they are one thing.
                        "device": binding.device,
                        "name": binding.name,
                        "kind": binding.proxy_type,
                        "state": ai::state_summary(rt, *b),
                        "active": active,
                        "dummy": dummy,
                        // The state as the device reported it. `state` above is a sentence for
                        // a person; a UI drawing a dimmer or a channel grid needs the numbers
                        // and the lists behind it.
                        "raw": state,
                        // What this binding will actually accept — a control surface should
                        // offer a volume slider only where there is one.
                        "commands": contract.map(|c| c.commands.clone())
                            .unwrap_or_default(),
                        // And what it will say. A keypad's command list is empty by contract, so
                        // a dashboard reading only `commands` draws a tile that cannot do
                        // anything and does not say why. These are what it *sends*, which is the
                        // only interesting thing about a device that drives nothing.
                        "events": contract.map(|c| c.notifications.clone())
                            .unwrap_or_default(),
                        // Fake inputs are controlled from their declared state, not from a
                        // sensor-specific hard-coded panel. The dashboard needs the same schema
                        // the configurator already receives in `/project`.
                        "states": proxy.map(|p| p.state.iter().map(|(key, field)| json!({
                            "key": key,
                            "type": field.ty,
                            "title": field.label(key),
                        })).collect::<Vec<_>>()).unwrap_or_default(),
                        // `key_count` and `key_labels`, so four keys can be drawn and named.
                        // Same word `/project` uses, because it is the same thing.
                        "capabilities": contract.map(|c| c.caps.clone())
                            .unwrap_or_default(),
                        // `caps` is the compact dashboard spelling retained alongside the
                        // configurator/MCP spelling above.
                        "caps": contract.map(|c| c.caps.clone())
                            .unwrap_or_default(),
                        // Grouping, in the terms this feed is already in: bindings, not
                        // devices. A dashboard drawing a room needs to know that three of
                        // these tiles belong under a fourth, or it draws four things where
                        // the house has one.
                        "is_group": rt.is_group(binding.device),
                        "group": rt.group_binding_of(*b),
                        "members": rt.member_bindings_of(*b),
                    }))
                })
                .collect();
            json!({
                "id": r.id,
                "key": r.key,
                "title": r.title,
                "aliases": r.aliases,
                // Controls are a property of a resolved path, not merely of a television-shaped
                // device being present. Clients use this to hide the entire video surface when
                // there is nowhere a picture can end.
                "video_sink": rt.room_video_sink(r.id),
                "state": rt.room_state(r.id),
                // What the room's volume control should be *now*, from the box that owns it —
                // see `Runtime::room_volume`. `state.volume` beside it is only ever the last
                // thing somebody asked for, so a room nobody had touched had no volume, drew no
                // control, and could not be given one.
                "volume": rt.room_volume(r.id),
                // What the screen is showing when nothing else in Juno can name it — a set on
                // AirPlay, or on a jack nobody drew a cable to. Showable, not pickable: it is
                // deliberately not in `inputs`, because nothing switches a television to
                // AirPlay and a tile for it could only disappoint. See `Runtime::room_showing`.
                "showing": rt.room_showing(r.id),
                "devices": devices,
                // What this room can play, merged across every player that can reach it —
                // including the ones in a rack that are in no room at all. `devices` above is
                // what is *in* the room, which on a distributed-video house is a television and
                // nothing else, so a screen drawing channels from it would draw none.
                //
                // One entry per service rather than per box: see `Runtime::room_apps`.
                "apps": rt.room_apps(r.id),
                // Whether somebody has curated this room, which `apps` alone cannot say: an
                // empty list is both "nobody has put a shelf in here and nothing is routable
                // yet" and "somebody took everything off the shelf", and those want opposite
                // answers on screen. Without it every screen read an emptied shelf as no shelf
                // and fell back to showing one box's entire channel list — the exact opposite
                // of what emptying it meant. See `Runtime::shelved_apps`, which is `Option` for
                // this reason, and `/rooms`, which has always said so.
                "curated": rt.shelved_apps(r.id).is_some(),
                // And which players those entries refer to, so a screen can say what is free.
                "players": rt.room_players(r.id),
                // What the room can be switched to, which is not the same list: the house's own
                // screen is one of the two things somebody chooses between and is not a player.
                "inputs": rt.room_inputs(r.id),
                // What the navigators draw, in the order they draw it. `null` is a room nobody
                // has arranged, which draws everything it has — see `Room::tiles`.
                "tiles": r.tiles,
                // And which screen draws it, which is not always one in the room: a matrix feeds
                // one Pi to four of them. See `Runtime::room_navigator`.
                "navigator": rt.navigator_of(r.id),
                // Off the resident room lists. Sent rather than filtered out here, because this
                // is also the feed a screen finds the room it is standing in from — a hidden
                // room that vanished from the snapshot would take its devices with it.
                "hidden": r.hidden,
                // Which photograph, so a screen drawing `/room/background` can put a number on a
                // URL that otherwise never changes. See `Room::background`.
                "background": r.background,
            })
        })
        .collect();

    json!({
        "house": house_settings_json(rt),
        "rooms": rooms,
        "device_count": rt.project.devices.len(),
        "automations": automations_json(rt),
        "testing_mode": rt.testing_mode(),
        "memory_count": rt.project.memories.len(),
    })
}

/// What a device still needs before it can work, in the driver's own words for each one.
///
/// Empty is the ordinary case and means finished. Anything in here is a device that was added
/// without being set up — the wizard was skipped, or the flow never reached the end — and the
/// name is the property's, because that is the label the person will be typing next to.
fn missing_setup(rt: &Runtime, device: &crate::house::project::Device) -> Vec<String> {
    if device.simulation.is_some() {
        return Vec::new();
    }
    let Some(manifest) = rt.manifest_of(device.id) else {
        return Vec::new();
    };
    // Through the runtime, so a manifest default counts as answered: a property added to a
    // driver after a device was adopted is never stored on it, and reading only what is stored
    // marks every existing device unfinished for a question its own manifest answers.
    let answered = rt.resolved_properties(device.id);
    // Only what this device's own way in needs. A panel on the security protocol is not
    // unfinished for want of a client certificate it will never present, and flagging it would
    // hang a warning off the tree that nobody can clear.
    let mut missing: Vec<String> = manifest
        .properties_for(device.connection)
        .into_iter()
        .filter(|p| {
            p.required
                && match answered.get(&p.name) {
                    None => true,
                    // A required secret can ship with a blank default because the vendor account
                    // does not exist at build time. Present-but-blank is still unfinished setup.
                    Some(v) => v.as_str().is_some_and(str::is_empty),
                }
        })
        .map(|p| p.name.clone())
        .collect();
    // The same kind of unfinished and the worse one: without a bridge there is nothing on the
    // other end of any address it does have.
    if device.parent.is_none() && manifest.needs_parent().is_some() {
        missing.push("Bridge".into());
    }
    missing
}

/// Everything the configurator draws, in one request. It polls; one round trip beats five.
fn project_json(rt: &Runtime) -> Value {
    let devices: Vec<Value> = rt
        .project
        .devices
        .iter()
        .map(|d| {
            let bindings: Vec<Value> = rt
                .project
                .bindings_of(d.id)
                .map(|b| {
                    let contract = rt.contract_of(b.id);
                    let assigned_room = rt
                        .project
                        .rooms
                        .iter()
                        .find(|room| room.bindings.contains(&b.id));
                    let connected = contract
                        .is_some_and(|resolved| {
                            resolved.cap("is_video_source").as_bool() == Some(true)
                        })
                        .then(|| {
                            assigned_room.map_or_else(
                                || {
                                    rt.project.rooms.iter().any(|room| {
                                        rt.video_source_connected(room.id, b.id)
                                    })
                                },
                                |room| rt.video_source_connected(room.id, b.id),
                            )
                        });
                    // The binding's declared proxy type owns its state vocabulary. An adapter
                    // node may be briefly awaiting its refreshed resolved contract after core
                    // starts; falling back to its coordinator contract in that interval made a
                    // persisted `sensor` appear to have bridge fields (`count`, `online`) and
                    // hid its Detected source from the Connections canvas.
                    let proxy = rt.proxies.get(&b.proxy_type);
                    json!({
                        "id": b.id,
                        "name": b.name,
                        "kind": b.proxy_type,
                        // What else this same jack can be, when it is a combo port. Empty for
                        // everything that is only one thing, which is nearly everything — so
                        // the control that switches it appears only where there is a switch to
                        // make. Read off the driver rather than the binding, because the set
                        // is the hardware's and the current answer is this port's.
                        // Each with the contract's own title, because `ir_out` title-cased in
                        // a browser is `Ir out` and the contract already says `IR Output`.
                        "alternates": rt.manifest_of(d.id)
                            .and_then(|m| m.proxy.iter().find(|p| p.id == b.local))
                            .map(|p| {
                                let mut all = vec![p.ty.clone()];
                                all.extend(p.alternates.iter().cloned());
                                all
                            })
                            .filter(|all| all.len() > 1)
                            .map(|all| all.into_iter().map(|ty| {
                                let title = rt.proxies.get(&ty)
                                    .map(|p| p.title.clone())
                                    .unwrap_or_else(|| ty.clone());
                                json!({ "type": ty, "title": title })
                            }).collect::<Vec<_>>())
                            .unwrap_or_default(),
                        "state": ai::state_summary(rt, b.id),
                        // The summary is prose for a person to read; the controls need the
                        // numbers behind it, so a slider opens where the load actually sits
                        // rather than snapping there on first drag.
                        "values": rt.state_of(b.id).cloned().unwrap_or_default(),
                        // The last page this binding was asked to list, if it has been asked.
                        // Results arrive as a notification rather than as an answer to the
                        // command, so without this there is nowhere for a screen to see what
                        // came back — and bringing up a media driver means finding out whether
                        // anything did.
                        "results": rt.browse_results(b.id).map(|p| json!({
                            "items": p.items,
                            "total": p.total,
                            "searched": p.from_search,
                        })),
                        // What this device can be triggered on: the state keys its contract
                        // declares, and the notifications it actually emits. Each carries the
                        // name a person uses for it — nobody should have to read
                        // `level_changed` to build a rule.
                        // What this one can do, as the contract resolved it: how many keys a
                        // keypad has, what is printed on them, whether a bulb has color. The
                        // configurator builds button links and controls from these, and
                        // without them it would have to guess at the shape of the hardware.
                        "capabilities": contract.map(|c| c.caps.clone()).unwrap_or_default(),
                        // Narrowed to what this device reports, not everything its class can.
                        // A `media_player` carries `mute` because many can be muted; a VIZIO's
                        // SmartCast launcher cannot and declares no `has_mute`, and the
                        // connections canvas was still offering "Muted" beside the identical
                        // one from the set in the same device. See `StateField::requires`.
                        "states": proxy.map(|p| p.state.iter()
                            .filter(|(k, _)| contract.is_none_or(|c| c.reports(k)))
                            .map(|(k, f)| json!({
                                "key": k, "type": f.ty, "title": f.label(k),
                            })).collect::<Vec<_>>()).unwrap_or_default(),
                        "events": contract.map(|c| c.notifications.iter().map(|n| json!({
                            "name": n,
                            "title": proxy.and_then(|p| p.notifications.get(n))
                                .map(|sig| sig.label(n))
                                .unwrap_or_else(|| driver_sdk::proxy::schema::humanize(n)),
                            // Same shape as a command's, and for the same reason: the rule editor
                            // has to draw a field for whatever the trigger carries.
                            "params": ai::event_params(rt, b.id, n),
                        })).collect::<Vec<_>>()).unwrap_or_default(),
                        // Name, a rendered signature, and the same parameters structured.
                        // The configurator builds its controls from `params` — a slider needs
                        // the range, and a channel list needs the values — so that a proxy
                        // gets a usable control surface the day it is written, without anyone
                        // hand-writing a panel per device class.
                        "commands": contract.map(|c| c.commands.iter().map(|cmd| json!({
                            "name": cmd,
                            "signature": ai::signature(rt, b.id, cmd),
                            "params": ai::params(rt, b.id, cmd),
                            "title": proxy.and_then(|p| p.commands.get(cmd))
                                .map(|sig| sig.label(cmd))
                                .unwrap_or_else(|| driver_sdk::proxy::schema::humanize(cmd)),
                            // Driven by the house rather than by a person — see `internal` on
                            // the contract. Carried rather than filtered out here, because it is
                            // still how core drives the device and a screen that wanted to say so
                            // should be able to.
                            "internal": proxy.and_then(|p| p.commands.get(cmd))
                                .is_some_and(|sig| sig.internal),
                        })).collect::<Vec<_>>()).unwrap_or_default(),
                        "room": assigned_room.map(|room| room.title.clone()),
                        // Only meaningful for a declared video source. False is not an outage:
                        // the device may answer perfectly and still have no signal path to the
                        // display in the room where it was placed.
                        "connected": connected,
                        // Ticked as somewhere voice may come out, and what it does to the music
                        // when it does. Absent means not ticked, which is most bindings.
                        "voice_out": b.voice_out,
                        // Whether this CEC link is what drives its television, and the sentence
                        // to show when it is not. Absent on every binding that is not one.
                        //
                        // Computed rather than stored: it depends on what else is in the room,
                        // so a television adopted this afternoon has to change the answer without
                        // anything having been written to the screen.
                        "cec": rt.cec_status(b.id),
                    })
                })
                .collect();
            let persistent_simulation =
                d.simulation.is_some() || d.driver_id.starts_with("dummy.");
            json!({
                "id": d.id,
                "name": d.name,
                "driver_id": d.driver_id,
                // `dummy` is retained as an API compatibility spelling for persistent
                // simulation; the configurator presents it as Simulated.
                "dummy": persistent_simulation,
                "simulated": rt.testing_mode() || persistent_simulation,
                "simulated_from": d.simulation.as_ref().map(|simulation| simulation.source_driver.clone()),
                "aliases": d.context.aliases,
                "description": d.context.description,
                "notes": d.context.notes,
                "facts": d.context.facts,
                // A child shows its own properties; the inherited ones belong to the bridge
                // and are shown there, so nobody edits a copy that is not the real one.
                //
                // Minus the adapter's own state. `Up::Config` is opaque by design — a network key,
                // a service credential — and core stores it as a property because that is where a
                // device's durable facts live, not because it is one anybody sets. Sent to a
                // screen it became an editable row of raw JSON containing a password, which is
                // both a control that does nothing and a credential handed to every browser that
                // opens the page. A driver that wants some of it seen says so in a declared pane.
                "properties": d.properties.iter()
                    .filter(|(name, _)| name.as_str() != Runtime::ADAPTER_CONFIG_PROPERTY)
                    .map(|(name, value)| (name.clone(), value.clone()))
                    .collect::<serde_json::Map<String, Value>>(),
                "inherited": rt.project.resolved_properties(d.id),
                // Hue's startup light collection is the one-time effects_v2 capability scan.
                // Expose only the non-secret values each bulb reported so the scene editor never
                // offers an effect the light cannot run.
                "hue_effects_v2": rt.instance(d.id)
                    .and_then(|instance| instance.scratch.get("hue_effects_v2"))
                    .cloned()
                    .unwrap_or_else(|| json!([])),
                // What the driver said it needs and nobody has answered. A device can reach the
                // project before its setup does — skipped, or dropped in while the hardware is
                // still in a box — and this is what the tree hangs its warning off.
                //
                // Declared with no default and no value is most of the test — a property worth
                // declaring without one is a property the driver cannot work without — and a
                // property marked `required` also counts when its value is blank. Resolved, so
                // a bulb counts its bridge's address as answered rather than asking twice.
                "missing": missing_setup(rt, d),
                // The values a property is meant to be one of, where its driver named some.
                // Without this the pane draws every property as a box to type into, so "what is
                // connected to this input" was somebody spelling `chromecast` correctly from
                // memory. Only the ones with a list — a Hue application key has no options and
                // should not grow an empty dropdown.
                "property_options": rt.manifest_of(d.id).map(|m| m
                    .properties_for(d.connection)
                    .into_iter()
                    .filter(|p| !p.values.is_empty())
                    .map(|p| (p.name.clone(), json!(p.values)))
                    .collect::<serde_json::Map<String, Value>>())
                    .unwrap_or_default(),
                // Whether the controller can reach it at all, which is a different question
                // from what it is doing — see `Runtime::reachable`. A television that has been
                // unplugged at the wall reported "off" for the same reason one that is simply
                // switched off does, and nothing anywhere said which.
                "reachable": rt.reachable(d.id),
                // Answering, and refusing us. Reachability cannot say this — the request got
                // through and came back, which is what makes a stale credential the one failure
                // that looks like health from every other angle. See `Runtime::note_refused`.
                "refused": rt.refused(d.id),
                // Which way in this unit uses, and every way its driver offers. Both, because
                // the pane has to show the choice as a choice: a panel on the security
                // protocol and one on the automation protocol are the same driver, and only
                // this says which of them is in front of you.
                "connection": rt.connection_of(d.id).map(|c| c.id),
                "connections": rt.manifest_of(d.id).map(|m| m.control.iter().map(|c| json!({
                    "id": c.id,
                    "kind": c.kind.as_str(),
                    "name": c.name,
                    "patched": c.kind.is_patched(),
                })).collect::<Vec<_>>()).unwrap_or_default(),
                "parent": d.parent,
                "children": rt.project.children_of(d.id).map(|c| c.id).collect::<Vec<_>>(),
                // Group membership is a second, independent tree: `parent` is how a device is
                // reached, `group` is what it is controlled with. A Hue bulb has both.
                "group": d.group,
                "members": rt.members_of(d.id),
                "is_group": rt.is_group(d.id),
                "bindings": bindings,
            })
        })
        .collect();

    let rooms: Vec<Value> = rt
        .project
        .rooms
        .iter()
        .map(|r| {
            json!({
                "id": r.id,
                "key": r.key,
                "title": r.title,
                "floor": r.floor,
                "aliases": r.aliases,
                "labels": r.labels,
                "description": r.context.description,
                "notes": r.context.notes,
                "learned": r.context.learned,
                "facts": r.context.facts,
                "bindings": r.bindings,
                // Where the picture and the sound end up. The configurator has drawn a picker for
                // these since they existed and never had a value to draw it at, so it always read
                // "Work it out" however the room was actually set.
                "video_sink": r.video_sink,
                "audio_sink": r.audio_sink,
                // Whether a spoken reply may wake this room's audio, or should come out of the
                // endpoint that heard it.
                "voice_wake": r.voice_wake,
                // What the navigators draw for this room, in the order they draw it. Sent here
                // because the configurator is where it is arranged.
                "tiles": r.tiles,
                // Which screen draws it, worked out from the wiring — there is nothing to choose
                // any more, so there is only the answer. See `Runtime::navigator_of`.
                "navigator": rt.navigator_of(r.id),
                // Off the room lists in the apps people live with, and nowhere else. Sent here
                // because the configurator is where it is set, and is the one screen a hidden
                // room must always be visible on.
                "hidden": r.hidden,
                // The icon, if somebody chose one. Absent means the tree reads it off the name.
                "icon": r.icon,
            })
        })
        .collect();

    json!({
        "house": house_settings_json(rt),
        "testing_mode": rt.testing_mode(),
        "memory_count": rt.project.memories.len(),
        "rooms": rooms,
        // Flat, with `room` as an id, the same way a room carries its bindings as ids. The
        // client joins them; nesting would mean sending a house-wide scene nowhere or everywhere.
        "scenes": rt.project.scenes.iter()
            .map(crate::house::scene::to_json).collect::<Vec<_>>(),
        "devices": devices,
        // Kept for older configurators. Simulation is now a mode on every real driver, so no
        // separate development driver is advertised.
        "dev": rt.available_drivers().iter()
            .any(|driver| driver.origin == crate::driver::dummy::ORIGIN),
        "drivers": rt.available_drivers(),
        "automations": automations_json(rt),
        "discoverable": rt.discoverable().iter().map(|(id, name)| json!({
            "driver_id": id, "name": name,
        })).collect::<Vec<_>>(),
        "proxies": rt.proxies.iter().map(|p| json!({
            "name": p.name, "title": p.title, "category": p.category,
            "commands": p.commands.keys().collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
    })
}
